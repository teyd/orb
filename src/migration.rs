//! One-time import from the previous product. Never move an installed app directory.
use std::fs;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

pub fn import_legacy_data() -> Result<(), Box<dyn std::error::Error>> {
    import(
        &crate::storage::Storage::default_db_path(),
        &crate::config::ConfigFile::default_path(),
    )
}

pub(crate) fn import_settings(config: &Path) -> std::io::Result<()> {
    let Some(roaming) = config.parent() else {
        return Ok(());
    };
    let old_config = roaming.with_file_name("Spot").join("config.toml");
    if !config.try_exists()? && old_config.try_exists()? {
        fs::create_dir_all(roaming)?;
        let temp = config.with_extension("import.tmp");
        let text = fs::read_to_string(old_config)?;
        fs::write(
            &temp,
            text.replacen("# Spot configuration", "# Orb configuration", 1),
        )?;
        fs::rename(temp, config)?;
    }

    Ok(())
}

fn import(db: &Path, config: &Path) -> Result<(), Box<dyn std::error::Error>> {
    import_settings(config)?;
    let Some(local) = db.parent() else {
        return Ok(());
    };
    let legacy = local.with_file_name("Spot");
    let source = legacy.join("data.db");
    if !db.try_exists()? && source.try_exists()? {
        fs::create_dir_all(local)?;
        let temp = local.join(format!("import-{}.tmp", std::process::id()));
        // A SQLite snapshot includes committed WAL data even if the old client is still open.
        let conn = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute(
            "VACUUM INTO ?1",
            [temp.to_str().ok_or("Invalid database path")?],
        )?;
        fs::rename(temp, db)?;
        // Cached art is optional and can always be downloaded again.
        let _ = copy_images(&legacy.join("assets"), &local.join("assets"), 2);
    }
    Ok(())
}

fn copy_images(from: &Path, to: &Path, depth: u8) -> std::io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() && depth > 0 {
            copy_images(&entry.path(), &dest, depth - 1)?;
        } else if kind.is_file()
            && dest.extension().is_some_and(|ext| ext == "png")
            && !dest.exists()
        {
            fs::create_dir_all(to)?;
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_loads_legacy_preferences_before_database_bootstrap() {
        let root = std::env::temp_dir().join(format!("orb-preferences-{}", std::process::id()));
        fs::create_dir_all(root.join("Spot")).unwrap();
        fs::write(root.join("Spot/config.toml"), "autostart = true").unwrap();
        let file = crate::config::ConfigFile::new(root.join("Orb/config.toml"));
        assert!(file.load_or_create().unwrap().autostart);
        assert!(!root.join("Orb/data.db").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imports_wal_and_settings_once_without_overwriting_user_changes() {
        let root = std::env::temp_dir().join(format!("orb-import-{}", std::process::id()));
        let old = root.join("Spot");
        fs::create_dir_all(&old).unwrap();
        let db = root.join("Orb/data.db");
        let config = root.join("Orb/config.toml");
        let original = Connection::open(old.join("data.db")).unwrap();
        original.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE items(n INTEGER); INSERT INTO items VALUES(42);").unwrap();
        fs::write(old.join("config.toml"), "autostart = false").unwrap();
        import(&db, &config).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), "autostart = false");
        fs::write(&config, "autostart = true").unwrap();
        original.execute("DELETE FROM items", []).unwrap();
        import(&db, &config).unwrap();
        assert_eq!(fs::read_to_string(config).unwrap(), "autostart = true");
        let value: i32 = Connection::open(db)
            .unwrap()
            .query_row("SELECT n FROM items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, 42);
        drop(original);
        fs::remove_dir_all(root).unwrap();
    }
}
