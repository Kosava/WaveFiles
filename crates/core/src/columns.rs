//! Optional Details columns, in display order. IDs match the existing sort keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    pub id: u8,
    pub pixels: u16,
    pub shown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Columns(pub [Column; 4]);

const NAMES: [&str; 4] = ["size", "modified", "type", "permissions"];

impl Default for Columns {
    fn default() -> Self {
        Self(std::array::from_fn(|i| Column {
            id: i as u8 + 1,
            pixels: [84, 130, 96, 84][i],
            shown: true,
        }))
    }
}

impl Columns {
    pub fn parse(value: &str) -> Option<Self> {
        let mut result = Self::default();
        let mut seen = [false; 4];
        let mut parts = value.split(',');
        for slot in &mut result.0 {
            let (key, width) = parts.next()?.trim().split_once(':')?;
            let name = key.strip_prefix('-').unwrap_or(key);
            let i = NAMES.iter().position(|&n| n == name)?;
            if seen[i] {
                return None;
            }
            seen[i] = true;
            *slot = Column {
                id: i as u8 + 1,
                pixels: width.parse::<u16>().ok()?.clamp(64, 320),
                shown: key == name,
            };
        }
        parts.next().is_none().then_some(result)
    }

    // Reserve space for the icon, margins and an elastic filename. A narrow
    // pane drops columns from the right without altering the saved choices.
    pub fn layout(&self) -> impl Iterator<Item = (Column, u16)> + '_ {
        let mut needed = 172;
        self.0.iter().copied().map(move |col| {
            if col.shown {
                needed += col.pixels + 8;
            }
            (col, needed)
        })
    }
}

impl std::fmt::Display for Columns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, col) in self.0.iter().enumerate() {
            if i > 0 {
                write!(f, ",")?
            }
            if !col.shown {
                write!(f, "-")?
            }
            write!(f, "{}:{}", NAMES[col.id as usize - 1], col.pixels)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Settings;
    #[test]
    fn roundtrip() {
        let s = Settings::parse("columns = permissions:120,-size:80,modified:180,type:90");
        assert_eq!(s.columns.0[0].id, 4);
        assert!(!s.columns.0[1].shown);
        assert_eq!(s.columns.0[2].pixels, 180);
        assert_eq!(Settings::parse(&s.to_text()).columns, s.columns);
    }
    #[test]
    fn old_or_invalid() {
        for raw in [
            "",
            "size:70,size:70,type:80,modified:90",
            "bad:90,size:80,modified:180,type:90",
            "type:90",
            "type:90,size:80,permissions:90,modified:70,foo:80",
        ] {
            assert_eq!(
                Settings::parse(&format!("columns = {raw}")).columns,
                Columns::default()
            );
        }
        assert_eq!(
            Settings::parse("sidebar-width = 220").columns,
            Columns::default()
        );
    }
    #[test]
    fn fit_and_bounds() {
        let c = Columns::parse("-size:5,modified:500,type:70,permissions:96").unwrap();
        assert_eq!(c.0[0].pixels, 64);
        assert_eq!(
            c.layout().map(|(_, w)| w).collect::<Vec<_>>(),
            [172, 500, 578, 682]
        );
    }
}
