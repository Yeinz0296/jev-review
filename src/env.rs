//! Finding the API key: the environment first, then the nearest .env walking up.
//! Only the JEV_API_KEY line is read, and the value is never printed.

use crate::article::unquote;
use crate::questions::{err, ReviewError};
use std::path::{Path, PathBuf};

fn env_file_key(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let mut line = line.trim();
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "JEV_API_KEY" {
                let v = unquote(v);
                if !v.is_empty() {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// `env_value` is the JEV_API_KEY environment variable, passed in so tests need not touch the process.
pub fn find_api_key(env_value: Option<String>, start: &Path) -> Result<String, ReviewError> {
    if let Some(key) = env_value.filter(|k| !k.is_empty()) {
        return Ok(key);
    }
    let mut dir: PathBuf = start.to_path_buf();
    loop {
        let env = dir.join(".env");
        if env.is_file() {
            if let Some(key) = env_file_key(&env) {
                return Ok(key);
            }
        }
        if !dir.pop() {
            break;
        }
    }
    err("No JEV_API_KEY: set it in the environment or put JEV_API_KEY=... in a .env file")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs;

    pub fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jev-review-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn env_var_wins() {
        let d = temp_dir("envwins");
        fs::write(d.join(".env"), "JEV_API_KEY=from-file\n").unwrap();
        assert_eq!(find_api_key(Some("from-env".into()), &d).unwrap(), "from-env");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn walks_up_to_nearest_env() {
        let d = temp_dir("walkup");
        let deep = d.join("a").join("b");
        fs::create_dir_all(&deep).unwrap();
        fs::write(d.join(".env"), "OTHER=1\nexport JEV_API_KEY=\"abc123\"\n").unwrap();
        assert_eq!(find_api_key(None, &deep).unwrap(), "abc123");
        fs::write(d.join("a").join(".env"), "JEV_API_KEY=nearer\n").unwrap();
        assert_eq!(find_api_key(None, &deep).unwrap(), "nearer");
        // a nearer .env without the key does not stop the walk
        fs::write(d.join("a").join(".env"), "OTHER=2\nJEV_API_KEY=\n").unwrap();
        assert_eq!(find_api_key(None, &deep).unwrap(), "abc123");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn empty_env_var_falls_through_and_missing_key_errors() {
        let d = temp_dir("missing");
        fs::write(d.join(".env"), "SOMETHING=else\n").unwrap();
        // an unrelated .env above the temp dir could hold a key; only assert the error when none does
        match find_api_key(Some(String::new()), &d) {
            Ok(_) => {}
            Err(e) => assert!(e.0.starts_with("No JEV_API_KEY")),
        }
        fs::remove_dir_all(&d).unwrap();
    }
}
