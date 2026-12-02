//! Writing the `[bulb]` section of the config file, for `lifx-status setup`.
//!
//! Uses `toml_edit` so the rest of the file (comments, status order, hand
//! edits) is preserved exactly. Only `bulb.mac`, `bulb.ip` and `bulb.label`
//! are touched.

use std::io::ErrorKind;
use std::net::IpAddr;
use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, Value};

use crate::Error;
use crate::config::DEFAULT_CONFIG_TOML;
use crate::mac::Mac;

/// Point the config file at this bulb. Creates the file (and its directory)
/// from [`DEFAULT_CONFIG_TOML`] if it doesn't exist. Writes atomically.
pub fn ensure_bulb(path: &Path, mac: Mac, ip: IpAddr, label: Option<&str>) -> Result<(), Error> {
    // Write through a symlink (e.g. into a dotfiles repo) rather than
    // replacing the link with a plain file.
    let resolved = std::fs::canonicalize(path).ok();
    let path = resolved.as_deref().unwrap_or(path);
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => DEFAULT_CONFIG_TOML.to_string(),
        Err(e) => return Err(write_err(path, e)),
    };
    let updated = with_bulb(&text, mac, ip, label)
        .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| write_err(dir, e))?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, updated).map_err(|e| write_err(&tmp, e))?;
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(&tmp, meta.permissions()).map_err(|e| write_err(&tmp, e))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| write_err(path, e))
}

/// Return `text` with `[bulb]` set to these values. If there's no `[bulb]`
/// table it's added before the first table, so it sits under any header
/// comment at the top of the file.
pub fn with_bulb(
    text: &str,
    mac: Mac,
    ip: IpAddr,
    label: Option<&str>,
) -> Result<String, toml_edit::TomlError> {
    let mut doc: DocumentMut = text.parse()?;
    if doc.get("bulb").is_some_and(|b| !b.is_table()) {
        // e.g. an inline `bulb = { mac = "..." }`: replace it with a table.
        doc.remove("bulb");
    }
    if !doc.get("bulb").is_some_and(Item::is_table) {
        doc = insert_bulb_table(&doc.to_string()).parse()?;
    }
    let bulb = doc["bulb"]
        .as_table_mut()
        .expect("just ensured [bulb] is a table");
    set_str(bulb, "mac", &mac.to_string());
    set_str(bulb, "ip", &ip.to_string());
    match label {
        Some(l) => set_str(bulb, "label", l),
        None => {
            bulb.remove("label");
        }
    }
    Ok(doc.to_string())
}

/// Textually insert an empty `[bulb]` table before the first table header
/// line (or at the end). Doing this as text, rather than through
/// `toml_edit`, keeps the file's leading comments above it.
fn insert_bulb_table(text: &str) -> String {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            return format!("{}[bulb]\n\n{}", &text[..offset], &text[offset..]);
        }
        offset += line.len();
    }
    let sep = if text.is_empty() || text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{text}{sep}[bulb]\n")
}

/// Set a string value, keeping any comment that followed the old value.
fn set_str(table: &mut Table, key: &str, s: &str) {
    let mut value = Value::from(s);
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table[key] = Item::Value(value);
}

fn write_err(path: &Path, e: std::io::Error) -> Error {
    Error::Config(format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const OFFICE: Mac = Mac([0xd0, 0x73, 0xd5, 0x5b, 0xc3, 0x8d]);

    fn ip() -> IpAddr {
        "192.168.86.40".parse().unwrap()
    }

    #[test]
    fn default_text_gets_bulb_and_still_parses() {
        let text = with_bulb(DEFAULT_CONFIG_TOML, OFFICE, ip(), Some("Office")).unwrap();
        let c = Config::parse(&text).unwrap();
        let bulb = c.bulb.unwrap();
        assert_eq!(bulb.mac, OFFICE);
        assert_eq!(bulb.ip, Some(ip()));
        assert_eq!(bulb.label.as_deref(), Some("Office"));
        assert_eq!(c.statuses, Config::default().statuses);
        // Header comment stays at the top, [bulb] comes next.
        assert!(text.starts_with("# LIFX status widget config."));
        assert!(text.find("[bulb]").unwrap() < text.find("[behaviour]").unwrap());
    }

    #[test]
    fn updating_only_touches_bulb_lines() {
        let original = "# my config\n\n[bulb]\nmac = \"d0:73:d5:00:00:01\" # old bulb\nip = \"10.0.0.1\"\nlabel = \"Old\"\n\n[behaviour]\n# faster please\npoll_interval_secs = 5\n\n[[status]]\nname = \"Busy\"  # mine\nhue = 0\nsaturation = 1.0\nbrightness = 0.3\nkelvin = 3500\n";
        let text = with_bulb(original, OFFICE, ip(), Some("Office")).unwrap();
        let expected = original
            .replace("d0:73:d5:00:00:01", "d0:73:d5:5b:c3:8d")
            .replace("10.0.0.1", "192.168.86.40")
            .replace("\"Old\"", "\"Office\"");
        assert_eq!(text, expected);
    }

    #[test]
    fn file_without_bulb_gets_one_before_first_table() {
        let original = "# header\n\n[behaviour]\npoll_interval_secs = 5\n";
        let text = with_bulb(original, OFFICE, ip(), None).unwrap();
        assert_eq!(
            text,
            "# header\n\n[bulb]\nmac = \"d0:73:d5:5b:c3:8d\"\nip = \"192.168.86.40\"\n\n[behaviour]\npoll_interval_secs = 5\n"
        );
    }

    #[test]
    fn empty_file_gets_bulb() {
        let text = with_bulb("", OFFICE, ip(), None).unwrap();
        assert_eq!(Config::parse(&text).unwrap().bulb.unwrap().mac, OFFICE);
    }

    #[test]
    fn no_label_removes_old_label() {
        let text = with_bulb(
            "[bulb]\nmac = \"d073d55bc38d\"\nlabel = \"Old\"\n",
            OFFICE,
            ip(),
            None,
        )
        .unwrap();
        assert!(!text.contains("label"));
    }

    #[test]
    fn label_with_quotes_is_escaped() {
        let text = with_bulb("", OFFICE, ip(), Some("Korny's \"status\" light")).unwrap();
        let c = Config::parse(&text).unwrap();
        assert_eq!(
            c.bulb.unwrap().label.as_deref(),
            Some("Korny's \"status\" light")
        );
    }

    #[test]
    fn inline_bulb_table_is_replaced() {
        let text = with_bulb("bulb = { mac = \"d073d55bc301\" }\n", OFFICE, ip(), None).unwrap();
        let c = Config::parse(&text).unwrap();
        assert_eq!(c.bulb.unwrap().mac, OFFICE);
    }

    #[test]
    fn ensure_bulb_writes_through_symlink() {
        let dir = std::env::temp_dir().join(format!("lifx-status-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.toml");
        let link = dir.join("config.toml");
        std::fs::write(&real, "# mine\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        ensure_bulb(&link, OFFICE, ip(), None).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(std::fs::read_to_string(&real).unwrap().contains("[bulb]"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ensure_bulb_creates_then_updates_file() {
        let dir = std::env::temp_dir().join(format!("lifx-status-test-{}", std::process::id()));
        let path = dir.join("sub/config.toml");
        let _ = std::fs::remove_dir_all(&dir);

        ensure_bulb(&path, OFFICE, ip(), Some("Office")).unwrap();
        let created = std::fs::read_to_string(&path).unwrap();
        assert!(created.contains("[[status]]"));
        assert_eq!(Config::load(&path).unwrap().bulb.unwrap().mac, OFFICE);

        let edited = created.replace("[behaviour]", "# hand edit\n[behaviour]");
        std::fs::write(&path, &edited).unwrap();
        ensure_bulb(&path, OFFICE, "192.168.86.41".parse().unwrap(), None).unwrap();
        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(updated.contains("# hand edit\n[behaviour]"));
        assert!(updated.contains("192.168.86.41"));
        assert!(!path.with_extension("toml.tmp").exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
