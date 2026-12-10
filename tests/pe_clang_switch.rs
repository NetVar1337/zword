//! Clang 22 PE x64 switch tables, built from fixtures/pe_clang_switch/switch.c
//! with -O0/-O2 and linked with lld-link /dll /noentry /nodefaultlib.

#[path = "common/native_fixtures.rs"]
mod fixtures;

use zword::{
    analysis::{self, AnalysisStatus, Limits},
    image::Image,
};

const ENTRY: u64 = 0x180001000;
const LIMITS: Limits = Limits {
    max_instructions: 256,
    max_blocks: 64,
};
const O0: &[u8] = include_bytes!("fixtures/pe_clang_switch/o0.dll");
const O2: &[u8] = include_bytes!("fixtures/pe_clang_switch/o2.dll");

fn analyze(bytes: &[u8]) -> analysis::FunctionGraph {
    let scratch = fixtures::Scratch::new("pe-clang-switch");
    let path = fixtures::write(&scratch.0, bytes);
    let image = Image::open(&path).unwrap();
    analysis::analyze_function(&image, ENTRY, LIMITS).unwrap()
}

#[test]
fn clang_switches_follow_every_case() {
    for (bytes, jump, offsets) in [
        (O0, 0x30, &[0x32, 0x3d, 0x4c, 0x59, 0x66, 0x73, 0x82][..]),
        (
            O2,
            0x13,
            &[0x15, 0x2c, 0x20, 0x24, 0x1c, 0x32, 0x36, 0x28][..],
        ),
    ] {
        let graph = analyze(bytes);
        assert_eq!(
            graph.status,
            AnalysisStatus::Complete,
            "{:?}",
            graph.warnings
        );
        let record = graph
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find(|r| r.address == ENTRY + jump)
            .unwrap();
        let evidence = record.jump_table.as_ref().expect("jump table");
        let targets: Vec<_> = evidence.entries.iter().map(|e| e.target_address).collect();
        assert_eq!(
            targets,
            offsets
                .iter()
                .map(|offset| ENTRY + offset)
                .collect::<Vec<_>>()
        );
        for target in targets {
            assert!(graph.blocks.iter().any(|b| b.start == target));
        }
        if jump == 0x30 {
            assert!(graph.blocks.iter().any(|b| b.start == ENTRY + 0x91));
        }
    }
}

#[test]
fn both_optimizations_render_the_case_behavior() {
    for (bytes, count) in [(O0, 7), (O2, 8)] {
        let scratch = fixtures::Scratch::new("pe-clang-switch-text");
        let path = fixtures::write(&scratch.0, bytes);
        let image = Image::open(&path).unwrap();
        let graph = analysis::analyze_function(&image, ENTRY, LIMITS).unwrap();
        let names = zword::decompile::callees::CalleeNames::build(&image, None);
        let output = zword::decompile::pipeline::run_with(
            &graph,
            &zword::decompile::pipeline::Context::current(),
            &names,
        );
        let text = output.decompilation.text();
        assert!(text.contains("switch ("), "{text}");
        for value in 0..count {
            assert!(text.contains(&format!("case {value}:")), "{text}");
        }
        assert!(!text.contains("__jump_indirect"), "{text}");
    }
}
#[test]
fn unsupported_masks_scales_and_noncode_targets_stay_unresolved() {
    for (offset, replacement) in [(0x404, 5), (0x40f, 0x4a), (0x600, 0)] {
        let mut bytes = O2.to_vec();
        if offset == 0x600 {
            bytes[offset..offset + 4].copy_from_slice(&0u32.to_le_bytes());
        } else {
            bytes[offset] = replacement;
        }
        let graph = analyze(&bytes);
        assert_eq!(graph.status, AnalysisStatus::Partial);
        let jump = graph
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find(|r| r.address == ENTRY + 0x13)
            .unwrap();
        assert!(jump.jump_table.is_none());
    }
}
