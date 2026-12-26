//! Saved server addresses only. Authentication belongs to the GVfs mount operation.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub fn address(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) || raw.contains(['?', '#', '\\']) {
        return None;
    }
    let raw = raw.trim();
    if !crate::volumes::is_network_uri(raw) {
        return None;
    }
    let (_, rest) = raw.split_once("://")?;
    let authority = rest.split('/').next()?;
    // Do not pass passwords to a subprocess, even if encoded in userinfo.
    if authority.contains('%')
        || authority.matches('@').count() > 1
        || authority.chars().any(char::is_whitespace)
    {
        return None;
    }
    if let Some((user, _)) = authority.split_once('@') {
        if user.is_empty() || user.contains(':') {
            return None;
        }
    }
    let uri = url::Url::parse(raw).ok()?;
    let host = uri.host_str()?;
    if host.is_empty() || host.starts_with('-') || uri.password().is_some() || uri.port() == Some(0)
    {
        return None;
    }
    Some(format!("{}://{rest}", uri.scheme()))
}

pub fn supported(uri: &str) -> bool {
    uri.starts_with("sftp://") || uri.starts_with("smb://")
}

pub fn load(file: &Path) -> io::Result<Vec<String>> {
    let text = match fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut list = vec![];
    for line in text.lines() {
        if let Some(uri) = address(line).filter(|s| supported(s)) {
            if !list.contains(&uri) {
                list.push(uri)
            }
        }
    }
    Ok(list)
}

pub fn save(file: &Path, servers: &[String]) -> io::Result<()> {
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    for uri in servers {
        if !supported(uri) || address(uri).as_ref() != Some(uri) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        writeln!(tmp, "{uri}")?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate() {
        assert_eq!(
            address(" SFTP://ana@[::1]:2222/Moj folder ").as_deref(),
            Some("sftp://ana@[::1]:2222/Moj folder")
        );
        assert!(address("smb://domain;ana@nas/share/docs").is_some());
        for s in [
            "smb:///share",
            "sftp://me:secret@host",
            "sftp://me%3Asecret@host",
            "smb://a@b@nas",
            "sftp://host:90000",
            "smb://nas/x?password=x",
            "sftp://host\nsmb://nas/share",
            "file:///tmp",
            "sftp://a@-bad",
        ] {
            assert!(address(s).is_none(), "{s}")
        }
    }
    #[test]
    fn save_remove_and_reject_credentials() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("servers.conf");
        let list = vec![
            "smb://nas/share".into(),
            "sftp://me@host:2222/home/me".into(),
        ];
        save(&p, &list).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o077, 0);
        assert!(save(&p, &["smb://a:b@nas/share".into()]).is_err());
        assert_eq!(load(&p).unwrap(), list);
        save(&p, &list[1..]).unwrap();
        assert_eq!(load(&p).unwrap(), list[1..]);
        fs::write(
            &p,
            "smb://a:b@nas/share\nsftp://host\nsftp://host\nftp://host",
        )
        .unwrap();
        assert_eq!(load(&p).unwrap(), ["sftp://host"]);
    }
}
