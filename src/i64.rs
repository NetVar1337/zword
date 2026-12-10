//! Read-only access to 64-bit IDA database format version 6.
//!
//! The ID0 records and ID1 flags are database data, not verified original
//! executable bytes. Other database sections are not interpreted here.

mod functions;
mod id0;
mod id1;
mod types;

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use serde_json::{Value, json};

pub use id1::Range;

/// The maximum compressed or expanded size of one database section.
const MAX_SECTION_BYTES: u64 = 512 * 1024 * 1024;

/// Raw ID0 records and ID1 ranges from a version 6 64-bit database.
#[derive(Default)]
pub struct Database {
    pub records: Vec<(Vec<u8>, Vec<u8>)>,
    pub ranges: Vec<Range>,
    partial: Option<&'static str>,
}

impl Database {
    /// Open a database without changing it or creating IDA work files.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_sections(path, true, true)
    }

    fn open_sections(path: &Path, need_id0: bool, need_id1: bool) -> Result<Self> {
        let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let file_len = file.metadata()?.len();
        let mut header = [0u8; 32];
        file.read_exact(&mut header)
            .context("reading IDA database header")?;
        ensure!(&header[..4] == b"IDA2", "not a 64-bit IDA database");
        ensure!(header[4..6] == [0, 0], "invalid IDA database header");
        ensure!(
            &header[26..30] == b"\xdd\xcc\xbb\xaa",
            "invalid IDA database signature"
        );
        ensure!(
            u16::from_le_bytes([header[30], header[31]]) == 6,
            "unsupported IDA database format version (only version 6 is supported)"
        );
        let id0_offset = u64::from_le_bytes(header[6..14].try_into()?);
        let id1_offset = u64::from_le_bytes(header[14..22].try_into()?);
        ensure!(
            id0_offset != id1_offset,
            "overlapping IDA database sections"
        );
        let (records, partial) = if need_id0 {
            let id0 =
                read_section(&mut file, file_len, id0_offset).context("reading ID0 section")?;
            id0::parse(&id0).context("parsing ID0 section")?
        } else {
            (Vec::new(), None)
        };
        let ranges = if need_id1 {
            let id1 =
                read_section(&mut file, file_len, id1_offset).context("reading ID1 section")?;
            id1::parse(&id1).context("parsing ID1 section")?
        } else {
            Vec::new()
        };
        Ok(Self {
            records,
            ranges,
            partial,
        })
    }
}

/// Lazily parsed inventory of one immutable database snapshot.
#[derive(Default)]
pub struct Inventory {
    db: Database,
    records_loaded: bool,
    ranges_loaded: bool,
    functions: Option<Vec<Value>>,
    names: Option<Vec<Value>>,
    types: Option<Vec<Value>>,
    no_til: bool,
    function_partial: Vec<&'static str>,
    name_partial: Vec<&'static str>,
}

impl Inventory {
    /// Query the same snapshot path throughout this inventory's lifetime.
    pub fn query(
        &mut self,
        path: &Path,
        section: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value> {
        ensure!(
            matches!(
                section,
                "records" | "ranges" | "flags" | "functions" | "names" | "types"
            ),
            "unknown i64 section"
        );
        ensure!((1..=256).contains(&limit), "i64 page limit must be 1..=256");
        if section == "types" {
            if self.types.is_none() && !self.no_til {
                match read_til(path)? {
                    Some(til) => {
                        self.types =
                            Some(types::inventory(&til).context("parsing TIL type inventory")?)
                    }
                    None => self.no_til = true,
                }
            }
            if self.no_til {
                let mut page = inventory_page(section, &[], offset, limit)?;
                page["availability"] = json!("no_til_section");
                return Ok(page);
            }
            return inventory_page(section, self.types.as_deref().unwrap(), offset, limit);
        }
        let need_id0 = matches!(section, "records" | "functions" | "names") && !self.records_loaded;
        let need_id1 = matches!(section, "ranges" | "flags" | "names") && !self.ranges_loaded;
        if need_id0 || need_id1 {
            let parsed = Database::open_sections(path, need_id0, need_id1)?;
            if need_id0 {
                self.db.records = parsed.records;
                self.db.partial = parsed.partial;
                self.records_loaded = true;
            }
            if need_id1 {
                self.db.ranges = parsed.ranges;
                self.ranges_loaded = true;
            }
        }
        let db = &self.db;
        if section == "functions" {
            if !db.records.iter().any(|(key, _)| key == b"N$ funcs") {
                let mut page = inventory_page(section, &[], offset, limit)?;
                let mut reasons = vec!["missing_$ funcs_netnode"];
                reasons.extend(db.partial);
                mark_partial(&mut page, &reasons);
                return Ok(page);
            }
            if self.functions.is_none() {
                self.functions = Some(functions::inventory_bounded(
                    &db.records,
                    &mut self.function_partial,
                )?);
            }
            let mut page =
                inventory_page(section, self.functions.as_deref().unwrap(), offset, limit)?;
            let mut reasons = self.function_partial.clone();
            reasons.extend(db.partial);
            mark_partial(&mut page, &reasons);
            return Ok(page);
        }
        if section == "names" {
            if self.names.is_none() {
                self.names = Some(functions::names_bounded(
                    &db.records,
                    &db.ranges,
                    &mut self.name_partial,
                )?);
            }
            let mut page = inventory_page(section, self.names.as_deref().unwrap(), offset, limit)?;
            let mut reasons = self.name_partial.clone();
            reasons.extend(db.partial);
            mark_partial(&mut page, &reasons);
            return Ok(page);
        }
        let total = match section {
            "records" => db.records.len(),
            "ranges" => db.ranges.len(),
            "flags" => db.ranges.iter().map(|range| range.flags.len()).sum(),
            _ => unreachable!(),
        };
        let start = offset.min(total);
        let mut rows = Vec::new();
        match section {
            "records" => {
                let mut size = 0usize;
                for (key, value) in db.records.iter().skip(start).take(limit) {
                    let encoded_size = key.len().div_ceil(3) * 4 + value.len().div_ceil(3) * 4;
                    if !rows.is_empty() && size + encoded_size > 256 * 1024 {
                        break;
                    }
                    size += encoded_size;
                    rows.push(json!({"key_base64": STANDARD.encode(key), "value_base64": STANDARD.encode(value)}));
                }
            }
            "ranges" => {
                for range in db.ranges.iter().skip(start).take(limit) {
                    rows.push(json!({"start": format!("0x{:x}", range.start), "end": format!("0x{:x}", range.end), "flags_count": range.flags.len()}));
                }
            }
            "flags" => {
                let mut skip = start;
                for range in &db.ranges {
                    if skip >= range.flags.len() {
                        skip -= range.flags.len();
                        continue;
                    }
                    for (index, flag) in range
                        .flags
                        .iter()
                        .enumerate()
                        .skip(skip)
                        .take(limit - rows.len())
                    {
                        rows.push(json!({"address": format!("0x{:x}", range.start + index as u64), "flags": flag, "initialized": flag & 0x100 != 0, "byte": flag & 0xff}));
                    }
                    skip = 0;
                    if rows.len() == limit {
                        break;
                    }
                }
            }
            _ => unreachable!(),
        }
        let next = start + rows.len();
        let mut page = json!({
            "source": "ida_database",
            "observation": "database_derived_not_original_file",
            "section": section,
            "offset": start,
            "total": total,
            "next_offset": (next < total).then_some(next),
            "rows": rows,
        });
        if section == "records" {
            mark_partial(&mut page, &db.partial.into_iter().collect::<Vec<_>>());
        }
        Ok(page)
    }
}

/// Return a bounded page of database observations.
pub fn query(path: &Path, section: &str, offset: usize, limit: usize) -> Result<Value> {
    Inventory::default().query(path, section, offset, limit)
}

fn mark_partial(page: &mut Value, reasons: &[&str]) {
    if !reasons.is_empty() {
        page["partial"] = json!(true);
        page["partial_reasons"] = json!(reasons);
    }
}

fn inventory_page(section: &str, rows: &[Value], offset: usize, limit: usize) -> Result<Value> {
    let total = rows.len();
    let start = offset.min(total);
    let mut page = Vec::new();
    let mut size = 0usize;
    for mut row in rows.iter().skip(start).take(limit).cloned() {
        let mut row_size = serde_json::to_vec(&row)?.len();
        if row_size > 256 * 1024 {
            if let Some(fields) = row.as_object_mut() {
                for value in fields.values_mut() {
                    if let Some(text) = value.as_str() {
                        if text.len() > 16 * 1024 {
                            let mut end = 16 * 1024;
                            while !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            *value = json!(&text[..end]);
                        }
                    }
                }
                fields.insert("truncated".into(), json!(true));
                fields.insert("reason".into(), json!("row_exceeds_response_size_limit"));
            }
            row_size = serde_json::to_vec(&row)?.len();
            if row_size > 256 * 1024 {
                row = json!({"truncated": true, "reason": "row_exceeds_response_size_limit"});
                row_size = serde_json::to_vec(&row)?.len();
            }
        }
        if !page.is_empty() && size + row_size > 256 * 1024 {
            break;
        }
        size += row_size;
        page.push(row);
    }
    let next = start + page.len();
    Ok(json!({
        "source": "ida_database",
        "observation": "database_derived_not_original_file",
        "section": section,
        "offset": start,
        "total": total,
        "next_offset": (next < total).then_some(next),
        "rows": page,
    }))
}

/// Exercise the three section parsers directly in the defensive-input harness.
#[doc(hidden)]
pub fn fuzz_sections(data: &[u8]) -> bool {
    let a = id0::parse(data).is_ok();
    let b = id1::parse(data).is_ok();
    let c = types::inventory(data).is_ok();
    a || b || c
}

fn read_til(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let file_len = file.metadata()?.len();
    let mut header = [0u8; 56];
    file.read_exact(&mut header)
        .context("reading IDA database header")?;
    ensure!(
        &header[..4] == b"IDA2" && header[4..6] == [0, 0],
        "not a 64-bit IDA database"
    );
    ensure!(
        &header[26..30] == b"\xdd\xcc\xbb\xaa" && u16::from_le_bytes([header[30], header[31]]) == 6,
        "unsupported IDA database format"
    );
    let offset = u64::from_le_bytes(header[48..56].try_into()?);
    if offset == 0 {
        return Ok(None);
    }
    read_section(&mut file, file_len, offset)
        .context("reading TIL section")
        .map(Some)
}

fn read_section(file: &mut File, file_len: u64, offset: u64) -> Result<Vec<u8>> {
    ensure!(
        offset >= 32 && offset.checked_add(9).is_some_and(|end| end <= file_len),
        "invalid section offset"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut header = [0u8; 9];
    file.read_exact(&mut header)?;
    let length = u64::from_le_bytes(header[1..].try_into()?);
    ensure!(
        length <= MAX_SECTION_BYTES
            && offset
                .checked_add(9)
                .and_then(|start| start.checked_add(length))
                .is_some_and(|end| end <= file_len),
        "invalid section length"
    );
    let input = file.take(length);
    let mut output = Vec::new();
    match header[0] {
        0 => {
            input.take(MAX_SECTION_BYTES + 1).read_to_end(&mut output)?;
        }
        2 => {
            ZlibDecoder::new(input)
                .take(MAX_SECTION_BYTES + 1)
                .read_to_end(&mut output)?;
        }
        codec => bail!("unsupported IDA section compression {codec}"),
    }
    ensure!(
        output.len() as u64 <= MAX_SECTION_BYTES,
        "expanded IDA section exceeds size limit"
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn with_database(bytes: &[u8], check: impl FnOnce(&Path)) {
        let path = std::env::temp_dir().join(format!(
            "zword-i64-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = File::create(&path).unwrap();
        file.write_all(bytes).unwrap();
        drop(file);
        check(&path);
        std::fs::remove_file(path).unwrap();
    }

    fn fixture() -> Vec<u8> {
        let mut tree = vec![0; 256];
        tree[4..6].copy_from_slice(&128u16.to_le_bytes());
        tree[6..10].copy_from_slice(&1u32.to_le_bytes());
        tree[10..14].copy_from_slice(&1u32.to_le_bytes());
        tree[14..18].copy_from_slice(&1u32.to_le_bytes());
        tree[19..29].copy_from_slice(b"B-tree v2\0");
        tree[132..134].copy_from_slice(&1u16.to_le_bytes());
        tree[138..140].copy_from_slice(&100u16.to_le_bytes());
        tree[228..230].copy_from_slice(&1u16.to_le_bytes());
        tree[230] = b'k';
        tree[231..233].copy_from_slice(&1u16.to_le_bytes());
        tree[233] = b'v';

        let mut flags = vec![0; 0x4000];
        flags[..4].copy_from_slice(b"VA*\0");
        flags[4..8].copy_from_slice(&3u32.to_le_bytes());
        flags[8..12].copy_from_slice(&1u32.to_le_bytes());
        flags[12..16].copy_from_slice(&2048u32.to_le_bytes());
        flags[16..20].copy_from_slice(&2u32.to_le_bytes());
        flags[20..28].copy_from_slice(&0x1000u64.to_le_bytes());
        flags[28..36].copy_from_slice(&0x1001u64.to_le_bytes());
        flags[0x2000..0x2004].copy_from_slice(&0x190u32.to_le_bytes());

        let mut data = vec![0; 96];
        data[..4].copy_from_slice(b"IDA2");
        data[6..14].copy_from_slice(&96u64.to_le_bytes());
        data[14..22].copy_from_slice(&(96u64 + 9 + tree.len() as u64).to_le_bytes());
        data[26..30].copy_from_slice(b"\xdd\xcc\xbb\xaa");
        data[30..32].copy_from_slice(&6u16.to_le_bytes());
        for section in [&tree, &flags] {
            data.push(0);
            data.extend_from_slice(&(section.len() as u64).to_le_bytes());
            data.extend_from_slice(section);
        }
        data
    }

    #[test]
    fn opens_records_and_initialized_bytes_read_only() {
        let data = fixture();
        with_database(&data, |path| {
            let db = Database::open(path).unwrap();
            assert_eq!(db.records, vec![(b"k".to_vec(), b"v".to_vec())]);
            assert_eq!(db.ranges[0].start, 0x1000);
            assert_eq!(db.ranges[0].flags, [0x190]);
            assert_eq!(std::fs::read(path).unwrap(), data);
        });
    }

    #[test]
    fn query_pages_database_data_and_rejects_bad_requests() {
        with_database(&fixture(), |path| {
            let records = query(path, "records", 0, 1).unwrap();
            assert_eq!(records["rows"][0]["key_base64"], "aw==");
            assert_eq!(records["rows"][0]["value_base64"], "dg==");
            assert_eq!(records["observation"], "database_derived_not_original_file");
            assert!(records["next_offset"].is_null());
            let ranges = query(path, "ranges", 0, 1).unwrap();
            assert_eq!(ranges["rows"][0]["start"], "0x1000");
            let flags = query(path, "flags", 0, 1).unwrap();
            assert_eq!(flags["rows"][0]["address"], "0x1000");
            assert_eq!(flags["rows"][0]["initialized"], true);
            assert_eq!(flags["rows"][0]["byte"], 0x90);
            assert_eq!(query(path, "flags", 1, 1).unwrap()["rows"], json!([]));
            assert_eq!(
                query(path, "types", 0, 1).unwrap()["availability"],
                "no_til_section"
            );
            assert_eq!(query(path, "names", 0, 1).unwrap()["rows"], json!([]));
            assert_eq!(query(path, "functions", 0, 1).unwrap()["partial"], true);
            assert!(query(path, "flags", 0, 0).is_err());
            assert!(query(path, "flags", 0, 257).is_err());
            assert!(query(path, "other", 0, 1).is_err());
        });
    }

    #[test]
    fn selects_sections_and_reuses_snapshot_inventory() {
        let mut bytes = fixture();
        bytes[105 + 19] = 0xff;
        with_database(&bytes, |path| {
            let mut inventory = Inventory::default();
            assert_eq!(
                inventory.query(path, "flags", 0, 1).unwrap()["rows"][0]["byte"],
                0x90
            );
            assert!(inventory.query(path, "records", 0, 1).is_err());
            std::fs::write(path, b"changed").unwrap();
            assert_eq!(
                inventory.query(path, "flags", 0, 1).unwrap()["rows"][0]["byte"],
                0x90
            );
        });
    }

    #[test]
    fn oversized_rows_are_truncated_without_losing_pagination() {
        let rows = vec![
            json!({"name": "a".repeat(300_000)}),
            json!({"name": "next"}),
        ];
        let page = inventory_page("types", &rows, 0, 1).unwrap();
        assert_eq!(page["rows"][0]["truncated"], true);
        assert_eq!(page["rows"][0]["name"].as_str().unwrap().len(), 16 * 1024);
        assert_eq!(page["next_offset"], 1);
    }

    #[test]
    fn opens_zlib_sections() {
        use flate2::{Compression, write::ZlibEncoder};
        let source = fixture();
        let tree_end = 96 + 9 + 256;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&source[105..tree_end]).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut data = source[..96].to_vec();
        data[14..22].copy_from_slice(&(105u64 + compressed.len() as u64).to_le_bytes());
        data.push(2);
        data.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
        data.extend_from_slice(&compressed);
        data.extend_from_slice(&source[tree_end..]);
        with_database(&data, |path| {
            assert_eq!(
                Database::open(path).unwrap().records,
                vec![(b"k".to_vec(), b"v".to_vec())]
            );
        });
    }

    #[test]
    fn rejects_bad_headers_and_truncated_sections() {
        let mut data = fixture();
        data[30] = 7;
        with_database(&data, |path| assert!(Database::open(path).is_err()));
        data[30] = 6;
        data.truncate(data.len() - 1);
        with_database(&data, |path| assert!(Database::open(path).is_err()));
    }
}
