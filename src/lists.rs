//! The keyboard layouts and time zones to choose from, read from the files the system has for them.

use std::{collections::BTreeMap, fs};

/// Something to choose: what is saved, and what people see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub name: String,
}

/// A choice in two steps: a layout and its variants, or a region and its cities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub item: Item,
    pub items: Vec<Item>,
}

fn item(id: &str, name: &str) -> Item {
    Item {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        String::new()
    })
}

pub fn layouts() -> Vec<Group> {
    parse_layouts(&read("/usr/share/X11/xkb/rules/evdev.lst"))
}

/// Falls back to US, which every system has, so there's always something to choose.
fn parse_layouts(list: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut section = "";
    for line in list.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((id, name)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim();
        match section {
            "layout" if id != "custom" => {
                groups.push(Group {
                    item: item(id, name),
                    items: vec![item("", "Standard")],
                });
            }
            "variant" => {
                if let Some((layout, name)) = name.split_once(": ")
                    && let Some(group) = groups.iter_mut().find(|g| g.item.id == layout)
                {
                    group.items.push(item(id, name));
                }
            }
            _ => {}
        }
    }
    if groups.is_empty() {
        groups.push(Group {
            item: item("us", "English (US)"),
            items: vec![item("", "Standard")],
        });
    }
    groups.sort_by(|a, b| a.item.name.cmp(&b.item.name));
    groups
}

pub fn time_zones() -> Vec<Group> {
    parse_time_zones(
        &read("/usr/share/zoneinfo/zone.tab"),
        &read("/usr/share/zoneinfo/iso3166.tab"),
    )
}

/// `zone.tab`, not the newer `zone1970.tab`: that one leaves out cities whose clocks agree with another
/// country's, so many people wouldn't find their own.
fn parse_time_zones(zones: &str, countries: &str) -> Vec<Group> {
    let countries: BTreeMap<&str, &str> = countries
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .collect();
    let mut regions: BTreeMap<&str, Vec<Item>> = BTreeMap::new();
    for line in zones.lines().filter(|l| !l.starts_with('#')) {
        let mut fields = line.split('\t');
        let (Some(country), Some(zone)) = (fields.next(), fields.nth(1)) else {
            continue;
        };
        let Some((region, _)) = zone.split_once('/') else {
            continue;
        };
        let city = zone.rsplit('/').next().unwrap_or(zone).replace('_', " ");
        let name = match countries.get(country) {
            Some(country) if *country != city => format!("{city}, {country}"),
            _ => city,
        };
        regions.entry(region).or_default().push(item(zone, &name));
    }
    let mut groups: Vec<Group> = regions
        .into_iter()
        .map(|(region, mut items)| {
            items.sort_by(|a, b| a.name.cmp(&b.name));
            Group {
                item: item(region, region),
                items,
            }
        })
        .collect();
    groups.push(Group {
        item: item("UTC", "UTC"),
        items: vec![item("UTC", "UTC")],
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_and_variants() {
        let list = "! model\n  pc105           Generic\n\n! layout\n  us              English (US)\n  \
            br              Portuguese (Brazil)\n  custom          A user-defined custom Layout\n\n\
            ! variant\n  intl            us: English (US, intl., with dead keys)\n  x  zz: Unknown\n\
            ! option\n  grp  Switching\n";
        let groups = parse_layouts(list);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].item, item("us", "English (US)"));
        assert_eq!(
            groups[0].items,
            [
                item("", "Standard"),
                item("intl", "English (US, intl., with dead keys)")
            ]
        );
        assert_eq!(groups[1].items, [item("", "Standard")]);
        assert_eq!(parse_layouts("")[0].item.id, "us");
    }

    #[test]
    fn time_zones_by_region() {
        let countries = "#code\nBR\tBrazil\nAR\tArgentina\nSG\tSingapore\n";
        let zones = "# comment\nBR\t-2332-04637\tAmerica/Sao_Paulo\tBrazil (southeast)\n\
            AR\t-3436-05827\tAmerica/Argentina/Buenos_Aires\tBuenos Aires\nSG\t+0117+10351\tAsia/Singapore\n";
        let groups = parse_time_zones(zones, countries);
        let names: Vec<_> = groups.iter().map(|g| g.item.name.as_str()).collect();
        assert_eq!(names, ["America", "Asia", "UTC"]);
        assert_eq!(
            groups[0].items,
            [
                item("America/Argentina/Buenos_Aires", "Buenos Aires, Argentina"),
                item("America/Sao_Paulo", "Sao Paulo, Brazil")
            ]
        );
        assert_eq!(groups[1].items, [item("Asia/Singapore", "Singapore")]);
        assert_eq!(parse_time_zones("", "").len(), 1);
    }

    #[test]
    fn the_real_files() {
        // Skipped where they aren't installed.
        let layouts = layouts();
        assert!(layouts.iter().any(|g| g.item.id == "us"));
        for group in time_zones() {
            assert!(!group.items.is_empty(), "{}", group.item.id);
        }
    }
}
