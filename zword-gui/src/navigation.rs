use serde::{Deserialize, Serialize};

use crate::engine::Function;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Location {
    pub address: String,
    pub label: String,
}

impl From<&Function> for Location {
    fn from(function: &Function) -> Self {
        Self {
            address: function.address.clone(),
            label: function.label().into_owned(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Back,
    Forward,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Trail {
    locations: Vec<Location>,
    cursor: usize,
}

impl Trail {
    pub fn current(&self) -> Option<&Location> {
        self.locations.get(self.cursor)
    }

    pub fn saved(&self) -> Self {
        const LIMIT: usize = 128;
        let start = self
            .cursor
            .saturating_sub(LIMIT / 2)
            .min(self.locations.len().saturating_sub(LIMIT));
        let locations = self
            .locations
            .iter()
            .skip(start)
            .take(LIMIT)
            .map(|location| Location {
                address: location.address.clone(),
                label: location.label[..location.label.floor_char_boundary(512)].to_owned(),
            })
            .collect();
        Self {
            locations,
            cursor: self.cursor - start,
        }
    }

    pub fn is_valid(&self) -> bool {
        if self.locations.is_empty() {
            return self.cursor == 0;
        }
        self.locations.len() <= 128
            && self.cursor < self.locations.len()
            && self
                .locations
                .iter()
                .all(|location| hex_target(&location.address).is_some())
    }

    pub fn visit(&mut self, target: Location) {
        if self
            .current()
            .is_some_and(|here| here.address == target.address)
        {
            return;
        }
        self.locations.truncate(self.cursor + 1);
        self.cursor = self.locations.len();
        self.locations.push(target);
    }

    fn destination(&self, direction: Direction) -> Option<usize> {
        let index = match direction {
            Direction::Back => self.cursor.checked_sub(1)?,
            Direction::Forward => self.cursor + 1,
        };
        (index < self.locations.len()).then_some(index)
    }

    pub fn can_step(&self, direction: Direction) -> bool {
        self.destination(direction).is_some()
    }

    pub fn step(&mut self, direction: Direction) -> Option<&Location> {
        self.cursor = self.destination(direction)?;
        self.current()
    }
}

pub(crate) fn hex_target(input: &str) -> Option<String> {
    let value = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))?;
    if value.is_empty() || !value.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(value, 16)
        .ok()
        .map(|address| format!("0x{address:x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_revisits_locations_and_new_navigation_discards_forward_branch() {
        let mut trail = Trail::default();
        let visit = |trail: &mut Trail, name: &str| {
            trail.visit(Location {
                address: name.into(),
                label: name.into(),
            })
        };
        assert!(trail.step(Direction::Back).is_none());
        visit(&mut trail, "0x1000");
        visit(&mut trail, "0x2000");
        visit(&mut trail, "0x3000");
        assert_eq!(trail.step(Direction::Back).unwrap().address, "0x2000");
        visit(&mut trail, "0x2000");
        assert_eq!(trail.step(Direction::Forward).unwrap().address, "0x3000");
        trail.step(Direction::Back);
        visit(&mut trail, "0x4000");
        assert!(trail.step(Direction::Forward).is_none());
        assert_eq!(trail.step(Direction::Back).unwrap().address, "0x2000");
    }

    #[test]
    fn quick_open_accepts_full_width_hex_and_rejects_malformed_addresses() {
        assert_eq!(
            hex_target("0XFFFFFFFFFFFFFFFF").as_deref(),
            Some("0xffffffffffffffff")
        );
        assert!(hex_target("0x10000000000000000").is_none());
        assert!(hex_target("0x").is_none());
        assert!(hex_target("0x+1").is_none());
        assert!(hex_target("sub_14000").is_none());
    }
}
