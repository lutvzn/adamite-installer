//! The touch keyboard's keys, for interfaces without GTK. They only draw it.

// shortcut: the same pages and rules as adamite-keyboard's keyboard.rs, which needs GTK. Move the shared
// part there if an interface without GTK stays.

use crate::pad::Button;

const SYMBOLS: usize = 1;
/// Every page without and with shift, in rows of 10, 9 and 9 keys. The last two are beside the space bar.
const PAGES: [[[&str; 3]; 2]; 2] = [
    [
        ["qwertyuiop", "asdfghjkl", "zxcvbnm,."],
        ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM!?"],
    ],
    [
        ["1234567890", "@#$%&-+()", "*\"':;!?/_"],
        ["~`|\\^=<>€£", "[]{},.§°¬", "«»¡¿¢¥±×÷"],
    ],
];
/// Letters that show others when held.
const HELD: [&str; 9] = [
    "aáàâãäåæ",
    "cç",
    "eéèêë",
    "iíìîï",
    "nñ",
    "oóòôõöøœ",
    "sß",
    "uúùûü",
    "yýÿ",
];
/// Where a game controller starts: at the g. A place is a column and a row.
const START: (i32, i32) = (9, 1);
/// How many columns there are. A letter takes two, so that a row can start half a key later.
pub const COLUMNS: i32 = 20;

/// The letter itself and what holding it offers, or nothing.
pub fn held(letter: char) -> Vec<char> {
    let lower = letter.to_ascii_lowercase();
    let Some(all) = HELD.iter().find(|h| h.starts_with(lower)) else {
        return Vec::new();
    };
    let upper = |c: char| match c {
        // Would become SS.
        'ß' => 'ẞ',
        _ => c.to_uppercase().next().unwrap_or(c),
    };
    all.chars()
        .map(|c| if lower == letter { c } else { upper(c) })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Char(char),
    Space,
    Backspace,
    Enter,
    Shift,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub what: What,
    pub column: i32,
    pub row: i32,
    pub width: i32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Shift {
    #[default]
    Off,
    /// For one character.
    Once,
    Locked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keyboard {
    page: usize,
    pub shift: Shift,
    /// Where a game controller is.
    cursor: (i32, i32),
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            page: 0,
            shift: Shift::Off,
            cursor: START,
        }
    }
}

impl Keyboard {
    pub fn is_symbols(&self) -> bool {
        self.page == SYMBOLS
    }

    pub fn keys(&self) -> Vec<Key> {
        let mut keys = Vec::with_capacity(33);
        let mut add = |what, column, row, width| {
            keys.push(Key {
                what,
                column,
                row,
                width,
            });
        };
        let rows = PAGES[self.page][usize::from(self.shift != Shift::Off)];
        for (row, start) in [(0, 0), (1, 1), (2, 3)] {
            for (i, c) in rows[row].chars().enumerate() {
                match (row, i) {
                    (2, 7) => add(What::Char(c), 3, 3, 2),
                    (2, 8) => add(What::Char(c), 15, 3, 2),
                    _ => add(What::Char(c), start + 2 * i as i32, row as i32, 2),
                }
            }
        }
        add(What::Shift, 0, 2, 3);
        add(What::Backspace, 17, 2, 3);
        add(What::Page, 0, 3, 3);
        add(What::Space, 5, 3, 10);
        add(What::Enter, 17, 3, 3);
        keys
    }

    /// The key under the controller.
    pub fn here(&self) -> Option<Key> {
        let (x, row) = self.cursor;
        self.keys()
            .into_iter()
            .find(|k| k.row == row && (k.column..k.column + k.width).contains(&x))
    }

    /// Moves the controller to the next key. Goes around at the edges.
    pub fn step(&mut self, to: Button) {
        let Some(Key { column, width, .. }) = self.here() else {
            return;
        };
        let (x, row) = self.cursor;
        let row = match to {
            Button::Up => (row + 3) % 4,
            Button::Down => (row + 1) % 4,
            _ => row,
        };
        // The second row is half a key shorter at both ends.
        let (first, last) = if row == 1 { (1, 18) } else { (0, 19) };
        let x = match to {
            Button::Left if column == first => last,
            Button::Left => column - 1,
            Button::Right if column + width > last => first,
            Button::Right => column + width,
            _ => x.clamp(first, last),
        };
        self.cursor = (x, row);
    }

    /// A character was typed, so shift for one character ends.
    pub fn typed(&mut self) {
        if self.shift == Shift::Once {
            self.shift = Shift::Off;
        }
    }

    /// Pressing it twice quickly locks it. The symbols always lock, since shift is their second page.
    pub fn press_shift(&mut self, twice: bool) {
        self.shift = match self.shift {
            Shift::Off if self.is_symbols() => Shift::Locked,
            Shift::Off => Shift::Once,
            Shift::Once if twice => Shift::Locked,
            _ => Shift::Off,
        };
    }

    /// Opens the symbols, or goes back to the letters.
    pub fn press_page(&mut self) {
        self.page = 1 - self.page;
        self.shift = Shift::Off;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character() {
        let mut all = String::from(" ");
        for rows in PAGES.iter().flatten() {
            assert_eq!(rows.map(|r| r.chars().count()), [10, 9, 9], "{rows:?}");
            all.extend(rows.iter().copied());
        }
        for c in ' '..='~' {
            assert!(all.contains(c), "{c} is missing");
        }
    }

    #[test]
    fn no_keys_on_top_of_each_other() {
        let mut taken = std::collections::HashSet::new();
        for key in Keyboard::default().keys() {
            for x in key.column..key.column + key.width {
                assert!(x < COLUMNS && taken.insert((x, key.row)), "{key:?}");
            }
        }
    }

    #[test]
    fn shift_pages_and_steps() {
        let mut keys = Keyboard::default();
        let first = |k: &Keyboard| k.keys()[0].what;
        keys.press_shift(false);
        assert_eq!(first(&keys), What::Char('Q'));
        keys.typed();
        assert_eq!(first(&keys), What::Char('q'));
        keys.press_shift(false);
        keys.press_shift(true);
        keys.typed();
        assert_eq!(keys.shift, Shift::Locked);
        keys.press_page();
        assert_eq!(first(&keys), What::Char('1'));
        keys.press_page();

        assert_eq!(keys.here().unwrap().what, What::Char('g'));
        keys.step(Button::Right);
        assert_eq!(keys.here().unwrap().what, What::Char('h'));
        // Down to the space bar and back up is the same letter.
        let before = keys.cursor;
        keys.step(Button::Down);
        keys.step(Button::Down);
        assert_eq!(keys.here().unwrap().what, What::Space);
        keys.step(Button::Up);
        keys.step(Button::Up);
        assert_eq!(keys.cursor, before);
    }

    #[test]
    fn held_letters() {
        assert_eq!(held('C'), ['C', 'Ç']);
        assert_eq!(held('S'), ['S', 'ẞ']);
        assert!(held('q').is_empty() && held('1').is_empty());
    }
}
