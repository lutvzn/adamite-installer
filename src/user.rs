//! The person who will use the new system.

/// Names that Adamite already uses, so `useradd` would refuse them after the disk was erased.
/// Made from the passwd, group and sysusers.d files of the image.
const RESERVED: &str = include_str!("../data/reserved-names");

/// The user and group IDs that /etc/login.defs gives people. Adamite's image uses none of them.
pub const IDS: std::ops::RangeInclusive<u32> = 1000..=60000;
pub const BAD_UID: &str = "The user ID has to be a number from 1000 to 60000.";
pub const BAD_GID: &str = "The group ID has to be a number from 1000 to 60000.";

/// No `Debug`, so that the password can't end up in a log.
pub struct User {
    pub full_name: String,
    pub name: String,
    pub password: String,
    pub uid: u32,
    /// Of the user's own group, which has the same name.
    pub gid: u32,
}

impl User {
    pub fn check(&self) -> Result<(), &'static str> {
        check_name(&self.name)?;
        check_full_name(&self.full_name)?;
        check_password(&self.password)?;
        if !IDS.contains(&self.uid) {
            return Err(BAD_UID);
        }
        if !IDS.contains(&self.gid) {
            return Err(BAD_GID);
        }
        Ok(())
    }
}

/// 0, which is never allowed, if it isn't a number.
pub fn parse_id(text: &str) -> u32 {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    text.parse().unwrap_or(0)
}

pub fn check_full_name(name: &str) -> Result<(), &'static str> {
    // These would end the field in /etc/passwd, or the part of it that is the name.
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, ':' | ','))
    {
        return Err("The full name can't have a colon or a comma.");
    }
    Ok(())
}

pub fn check_password(password: &str) -> Result<(), &'static str> {
    if password.is_empty() {
        return Err("Choose a password.");
    }
    if password.chars().any(char::is_control) {
        return Err("The password has a character that can't be typed when logging in.");
    }
    Ok(())
}

/// The first name in small letters, without accents. Empty if nothing is left of it.
pub fn suggest_name(full_name: &str) -> String {
    let first = full_name.split_whitespace().next().unwrap_or_default();
    // Splits an é into an e and its accent.
    let plain = gtk::glib::normalize(first, gtk::glib::NormalizeMode::Default).to_ascii_lowercase();
    plain
        .chars()
        .filter(char::is_ascii_lowercase)
        .take(32)
        .collect()
}

pub fn check_name(name: &str) -> Result<(), &'static str> {
    let letter = |c: char| c.is_ascii_lowercase() || c == '_';
    if name.is_empty() {
        return Err("Choose a username.");
    }
    if name.len() > 32 {
        return Err("The username can't be longer than 32 characters.");
    }
    if !name.starts_with(letter) {
        return Err("The username has to start with a small letter.");
    }
    if !name
        .chars()
        .all(|c| letter(c) || c.is_ascii_digit() || c == '-')
    {
        return Err("The username can only have small letters, digits, - and _.");
    }
    if RESERVED.lines().any(|reserved| reserved == name) || name.starts_with("nixbld") {
        return Err("The system already uses this username. Choose another one.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        for good in ["ana", "a", "_x", "ana-souza_2", &"a".repeat(32)] {
            assert_eq!(check_name(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "Ana",
            "2ana",
            "-ana",
            "ana souza",
            "ana:x",
            "ana\n",
            "josé",
            "../x",
            "root",
            "wheel",
            "linuxbrew",
            "nixbld-4",
            &"a".repeat(33),
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn suggestions() {
        for (full_name, name) in [
            ("Ana Souza", "ana"),
            ("  José  da Silva", "jose"),
            ("O'Neil", "oneil"),
            ("", ""),
            ("李", ""),
        ] {
            assert_eq!(suggest_name(full_name), name);
        }
    }

    #[test]
    fn names_and_passwords() {
        let check = |full_name: &str, password: &str| {
            User {
                full_name: full_name.into(),
                name: "ana".into(),
                password: password.into(),
                uid: 1000,
                gid: 1000,
            }
            .check()
        };
        assert_eq!(check("Ana Müller-Souza", "pass: wörd"), Ok(()));
        assert_eq!(check("", "x"), Ok(()));
        assert!(check("Ana:0:0", "x").is_err());
        assert!(check("Ana\nroot", "x").is_err());
        assert!(check("Ana", "").is_err());
        assert!(check("Ana", "x\nroot:y").is_err());
    }

    #[test]
    fn ids() {
        for (text, id) in [
            ("1000", 1000),
            ("60000", 60000),
            ("", 0),
            ("+1000", 0),
            ("10 00", 0),
            ("99999999999", 0),
        ] {
            assert_eq!(parse_id(text), id, "{text}");
        }
        let user = |uid, gid| User {
            full_name: String::new(),
            name: "ana".into(),
            password: "x".into(),
            uid,
            gid,
        };
        assert_eq!(user(1000, 60000).check(), Ok(()));
        assert_eq!(user(999, 1000).check(), Err(BAD_UID));
        assert_eq!(user(1000, 60001).check(), Err(BAD_GID));
        assert_eq!(user(0, 1000).check(), Err(BAD_UID));
    }
}
