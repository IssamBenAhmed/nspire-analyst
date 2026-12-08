use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nspire_transport::{
    NspireClient, NspireDeviceInfo, NspireEntry, NspireEntryType, TransportConfig, TransportError,
};
use thiserror::Error;

const DIR_CACHE_TTL: Duration = Duration::from_secs(3);
const READ_CACHE_TTL: Duration = Duration::from_secs(8);
const DEVINFO_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_READ_CACHE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum VfsError {
    #[error("entree introuvable: {0}")]
    NotFound(String),
    #[error("chemin parent introuvable: {0}")]
    ParentNotFound(String),
    #[error("existe deja: {0}")]
    AlreadyExists(String),
    #[error("est un dossier: {0}")]
    IsDirectory(String),
    #[error("n'est pas un dossier: {0}")]
    NotDirectory(String),
    #[error("dossier non vide: {0}")]
    DirectoryNotEmpty(String),
    #[error("chemin invalide: {0}")]
    InvalidPath(String),
    #[error("erreur transport: {0}")]
    Transport(#[from] TransportError),
}

pub type Result<T> = std::result::Result<T, VfsError>;

#[derive(Clone, Debug)]
pub struct VfsMeta {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub date_unix: u64,
}

#[derive(Clone, Debug)]
struct CachedDir {
    entries: Vec<NspireEntry>,
    fetched_at: Instant,
}

#[derive(Clone, Debug)]
struct CachedFileData {
    bytes: Arc<Vec<u8>>,
    fetched_at: Instant,
}

#[derive(Clone, Debug)]
struct CachedDevInfo {
    info: NspireDeviceInfo,
    fetched_at: Instant,
}

#[derive(Clone, Debug)]
struct StagedFile {
    bytes: Vec<u8>,
    dirty: bool,
    local_only: bool,
}

#[derive(Default)]
struct VfsState {
    dir_cache: HashMap<String, CachedDir>,
    read_cache: HashMap<String, CachedFileData>,
    devinfo_cache: Option<CachedDevInfo>,
    staged_files: BTreeMap<String, StagedFile>,
}

pub struct NspireVfs {
    client: NspireClient,
    state: Mutex<VfsState>,
}

impl NspireVfs {
    pub fn new(config: TransportConfig) -> Self {
        Self {
            client: NspireClient::start(config),
            state: Mutex::new(VfsState::default()),
        }
    }

    pub fn client(&self) -> &NspireClient {
        &self.client
    }

    pub fn ping(&self) -> Result<()> {
        Ok(self.client.ping()?)
    }

    /// Presence USB sans ouvrir de session (mode hors-ligne instantane).
    pub fn is_device_present(&self) -> bool {
        self.client.device_present()
    }

    pub fn volume_info(&self) -> Result<NspireDeviceInfo> {
        {
            let guard = self.state.lock().unwrap();
            if let Some(cached) = &guard.devinfo_cache {
                if cached.fetched_at.elapsed() < DEVINFO_CACHE_TTL {
                    return Ok(cached.info.clone());
                }
            }
        }
        let info = self.client.device_info()?;
        let mut guard = self.state.lock().unwrap();
        guard.devinfo_cache = Some(CachedDevInfo {
            info: info.clone(),
            fetched_at: Instant::now(),
        });
        Ok(info)
    }

    /// Retourne les infos volume sans jamais bloquer derriere un transfert USB actif.
    pub fn volume_info_nonblocking(&self) -> Option<NspireDeviceInfo> {
        {
            let guard = self.state.lock().unwrap();
            if let Some(cached) = &guard.devinfo_cache {
                if self.client.is_busy() || cached.fetched_at.elapsed() < DEVINFO_CACHE_TTL {
                    return Some(cached.info.clone());
                }
            } else if self.client.is_busy() {
                return None;
            }
        }
        self.volume_info().ok()
    }

    pub fn invalidate_all(&self) {
        let mut guard = self.state.lock().unwrap();
        guard.dir_cache.clear();
        guard.read_cache.clear();
        guard.devinfo_cache = None;
    }

    pub fn stat(&self, raw_path: &str) -> Result<VfsMeta> {
        let path = normalize_path(raw_path)?;
        if is_noise_path(&path) {
            return Err(VfsError::NotFound(path));
        }
        if path == "/" {
            return Ok(VfsMeta {
                name: String::new(),
                path: "/".to_string(),
                is_dir: true,
                size: 0,
                date_unix: 0,
            });
        }

        // Check staged overlay first
        {
            let guard = self.state.lock().unwrap();
            if let Some((canonical, staged)) = find_staged_ci(&guard.staged_files, &path) {
                let (_, name) = split_parent(&canonical)?;
                return Ok(VfsMeta {
                    name,
                    path: canonical,
                    is_dir: false,
                    size: staged.bytes.len() as u64,
                    date_unix: 0,
                });
            }
        }

        let resolved = self.resolve_existing_path(&path)?;
        let (parent, name) = split_parent(&resolved)?;
        let entries = self.list_dir_raw(&parent)?;
        if let Some(item) = entries.into_iter().find(|e| e.name.eq_ignore_ascii_case(&name)) {
            let real_path = join_path(&parent, &item.name);
            return Ok(VfsMeta {
                name: item.name,
                path: real_path,
                is_dir: item.entry_type == NspireEntryType::Directory,
                size: item.size,
                date_unix: item.date,
            });
        }
        Err(VfsError::NotFound(path))
    }

    pub fn list_dir(&self, raw_path: &str) -> Result<Vec<VfsMeta>> {
        let path = normalize_path(raw_path)?;
        if is_noise_path(&path) {
            return Err(VfsError::NotFound(path));
        }
        let canonical_dir = if path == "/" {
            "/".to_string()
        } else {
            let meta = self.stat(&path)?;
            if !meta.is_dir {
                return Err(VfsError::NotDirectory(path));
            }
            meta.path
        };

        let remote_entries = self.list_dir_raw(&canonical_dir)?;
        let mut by_lower: HashMap<String, VfsMeta> = HashMap::new();
        for e in remote_entries {
            let p = join_path(&canonical_dir, &e.name);
            by_lower.insert(
                e.name.to_ascii_lowercase(),
                VfsMeta {
                    name: e.name,
                    path: p,
                    is_dir: e.entry_type == NspireEntryType::Directory,
                    size: e.size,
                    date_unix: e.date,
                },
            );
        }

        // Merge local staged files belonging directly to canonical_dir
        {
            let guard = self.state.lock().unwrap();
            for (staged_path, staged) in &guard.staged_files {
                if let Ok((p, name)) = split_parent(staged_path) {
                    if p.eq_ignore_ascii_case(&canonical_dir) {
                        by_lower.insert(
                            name.to_ascii_lowercase(),
                            VfsMeta {
                                name,
                                path: staged_path.clone(),
                                is_dir: false,
                                size: staged.bytes.len() as u64,
                                date_unix: 0,
                            },
                        );
                    }
                }
            }
        }

        let mut list: Vec<VfsMeta> = by_lower.into_values().collect();
        list.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        Ok(list)
    }

    pub fn read_all(&self, raw_path: &str) -> Result<Arc<Vec<u8>>> {
        let path = normalize_path(raw_path)?;
        if is_noise_path(&path) {
            return Err(VfsError::NotFound(path));
        }
        {
            let guard = self.state.lock().unwrap();
            if let Some((_, staged)) = find_staged_ci(&guard.staged_files, &path) {
                return Ok(Arc::new(staged.bytes.clone()));
            }
        }

        let meta = self.stat(&path)?;
        if meta.is_dir {
            return Err(VfsError::IsDirectory(meta.path));
        }

        {
            let guard = self.state.lock().unwrap();
            if let Some(cached) = guard.read_cache.get(&meta.path) {
                if cached.fetched_at.elapsed() < READ_CACHE_TTL
                    && cached.bytes.len() as u64 == meta.size
                {
                    return Ok(Arc::clone(&cached.bytes));
                }
            }
        }

        let bytes = Arc::new(self.client.read_file(&meta.path).map_err(map_transport_err)?);
        let mut guard = self.state.lock().unwrap();
        let total_cached: usize = guard.read_cache.values().map(|v| v.bytes.len()).sum();
        if total_cached + bytes.len() > MAX_READ_CACHE_BYTES {
            guard.read_cache.clear();
        }
        guard.read_cache.insert(
            meta.path,
            CachedFileData {
                bytes: Arc::clone(&bytes),
                fetched_at: Instant::now(),
            },
        );
        Ok(bytes)
    }

    pub fn create_file(&self, raw_path: &str) -> Result<VfsMeta> {
        let path = normalize_path(raw_path)?;
        if is_noise_path(&path) {
            return Err(VfsError::InvalidPath(path));
        }
        if path == "/" {
            return Err(VfsError::IsDirectory(path));
        }
        let (parent, name) = split_parent(&path)?;
        let canonical_parent = if parent == "/" {
            "/".to_string()
        } else {
            let pmeta = self.stat(&parent).map_err(|_| VfsError::ParentNotFound(parent.clone()))?;
            if !pmeta.is_dir {
                return Err(VfsError::NotDirectory(parent));
            }
            pmeta.path
        };
        let canonical_path = join_path(&canonical_parent, &name);
        if self.stat(&canonical_path).is_ok() {
            return Err(VfsError::AlreadyExists(canonical_path));
        }

        let mut guard = self.state.lock().unwrap();
        guard.staged_files.insert(
            canonical_path.clone(),
            StagedFile {
                bytes: Vec::new(),
                dirty: true,
                local_only: true,
            },
        );
        Ok(VfsMeta {
            name,
            path: canonical_path,
            is_dir: false,
            size: 0,
            date_unix: 0,
        })
    }

    pub fn stage_write(&self, raw_path: &str, bytes: Vec<u8>) -> Result<()> {
        let path = normalize_path(raw_path)?;
        let mut guard = self.state.lock().unwrap();
        let key = find_staged_ci(&guard.staged_files, &path)
            .map(|(k, _)| k)
            .unwrap_or(path);
        let local_only = guard.staged_files.get(&key).map(|s| s.local_only).unwrap_or(false);
        guard.staged_files.insert(
            key,
            StagedFile {
                bytes,
                dirty: true,
                local_only,
            },
        );
        Ok(())
    }

    pub fn commit_file(&self, raw_path: &str) -> Result<()> {
        let path = normalize_path(raw_path)?;
        let staged = {
            let guard = self.state.lock().unwrap();
            find_staged_ci(&guard.staged_files, &path).map(|(k, v)| (k, v.clone()))
        };
        let Some((canonical, entry)) = staged else {
            return Ok(());
        };
        if !entry.dirty {
            return Ok(());
        }

        // La calculatrice rejette les fichiers 0 octet / non-.tns vides lors des creations
        // intermediaires de l'Explorateur Windows : on garde les placeholders 0 octet en staging
        // local jusqu'a ce qu'ils recoivent des donnees (ou soient renommes).
        if entry.bytes.is_empty() && entry.local_only {
            return Ok(());
        }

        let committed_arc = Arc::new(entry.bytes);
        self.client
            .write_file(&canonical, (*committed_arc).clone())
            .map_err(map_transport_err)?;

        let mut guard = self.state.lock().unwrap();
        guard.staged_files.remove(&canonical);
        let total_cached: usize = guard.read_cache.values().map(|v| v.bytes.len()).sum();
        if total_cached + committed_arc.len() <= MAX_READ_CACHE_BYTES {
            guard.read_cache.insert(
                canonical.clone(),
                CachedFileData {
                    bytes: committed_arc,
                    fetched_at: Instant::now(),
                },
            );
        } else {
            guard.read_cache.remove(&canonical);
        }
        if let Ok((parent, _)) = split_parent(&canonical) {
            guard.dir_cache.remove(&parent);
        }
        guard.devinfo_cache = None;
        Ok(())
    }

    pub fn create_dir(&self, raw_path: &str) -> Result<VfsMeta> {
        let path = normalize_path(raw_path)?;
        if is_noise_path(&path) || path == "/" {
            return Err(VfsError::InvalidPath(path));
        }
        let (parent, name) = split_parent(&path)?;
        let canonical_parent = if parent == "/" {
            "/".to_string()
        } else {
            let pmeta = self.stat(&parent).map_err(|_| VfsError::ParentNotFound(parent.clone()))?;
            if !pmeta.is_dir {
                return Err(VfsError::NotDirectory(parent));
            }
            pmeta.path
        };
        let canonical_path = join_path(&canonical_parent, &name);
        if self.stat(&canonical_path).is_ok() {
            return Err(VfsError::AlreadyExists(canonical_path));
        }

        self.client
            .create_dir(&canonical_path)
            .map_err(map_transport_err)?;

        let mut guard = self.state.lock().unwrap();
        guard.dir_cache.remove(&canonical_parent);
        guard.devinfo_cache = None;

        Ok(VfsMeta {
            name,
            path: canonical_path,
            is_dir: true,
            size: 0,
            date_unix: 0,
        })
    }

    pub fn check_can_delete(&self, raw_path: &str) -> Result<()> {
        let meta = self.stat(raw_path)?;
        if meta.is_dir {
            let children = self.list_dir(&meta.path)?;
            if !children.is_empty() {
                return Err(VfsError::DirectoryNotEmpty(meta.path));
            }
        }
        Ok(())
    }

    pub fn delete_entry(&self, raw_path: &str) -> Result<()> {
        let path = normalize_path(raw_path)?;
        {
            let mut guard = self.state.lock().unwrap();
            if let Some((canonical, staged)) = find_staged_ci(&guard.staged_files, &path) {
                let local_only = staged.local_only;
                guard.staged_files.remove(&canonical);
                if local_only {
                    return Ok(());
                }
            }
        }

        let meta = self.stat(&path)?;
        if meta.is_dir {
            let children = self.list_dir(&meta.path)?;
            if !children.is_empty() {
                return Err(VfsError::DirectoryNotEmpty(meta.path));
            }
            self.client
                .delete_dir(&meta.path)
                .map_err(map_transport_err)?;
        } else {
            self.client
                .delete_file(&meta.path)
                .map_err(map_transport_err)?;
        }

        let mut guard = self.state.lock().unwrap();
        guard.read_cache.remove(&meta.path);
        guard.dir_cache.remove(&meta.path);
        if let Ok((parent, _)) = split_parent(&meta.path) {
            guard.dir_cache.remove(&parent);
        }
        guard.devinfo_cache = None;
        Ok(())
    }

    pub fn rename(&self, raw_src: &str, raw_dst: &str, replace_if_exists: bool) -> Result<()> {
        let src = normalize_path(raw_src)?;
        let dst = normalize_path(raw_dst)?;
        if src == "/" || dst == "/" || is_noise_path(&dst) {
            return Err(VfsError::InvalidPath(dst));
        }

        let (dst_parent, dst_name) = split_parent(&dst)?;
        let canonical_dst_parent = if dst_parent == "/" {
            "/".to_string()
        } else {
            let pmeta = self
                .stat(&dst_parent)
                .map_err(|_| VfsError::ParentNotFound(dst_parent.clone()))?;
            if !pmeta.is_dir {
                return Err(VfsError::NotDirectory(dst_parent));
            }
            pmeta.path
        };
        let canonical_dst = join_path(&canonical_dst_parent, &dst_name);

        if src.eq_ignore_ascii_case(&canonical_dst) {
            return Ok(());
        }

        // Case 1: staged local-only file rename. Snapshot HORS verrou :
        // resolve_existing_path -> list_dir_raw re-verrouille state (Mutex non
        // reentrant) = self-deadlock si resolve est appele sous le lock.
        let staged_match = {
            let guard = self.state.lock().unwrap();
            find_staged_ci(&guard.staged_files, &src).filter(|(_, s)| s.local_only)
        };
        if let Some((old_key, staged)) = staged_match {
            let existing_remote = self.resolve_existing_path(&canonical_dst).ok();
            if existing_remote.is_some() && !replace_if_exists {
                return Err(VfsError::AlreadyExists(canonical_dst));
            }
            if !staged.bytes.is_empty() {
                if let Some(target) = existing_remote {
                    let _ = self.client.delete_file(&target);
                }
                // Clone pour l'appel : en cas d'echec USB, reinsertion du staged
                // sous l'ancienne cle (sinon donnees + placeholder perdus).
                if let Err(e) = self
                    .client
                    .write_file(&canonical_dst, staged.bytes.clone())
                    .map_err(map_transport_err)
                {
                    let mut guard = self.state.lock().unwrap();
                    guard.staged_files.entry(old_key).or_insert(staged);
                    return Err(e);
                }
                let mut guard = self.state.lock().unwrap();
                if let Some((cur_key, _)) = find_staged_ci(&guard.staged_files, &src) {
                    guard.staged_files.remove(&cur_key);
                }
                guard.dir_cache.remove(&canonical_dst_parent);
                guard.read_cache.remove(&canonical_dst);
                guard.devinfo_cache = None;
                return Ok(());
            }
            let mut guard = self.state.lock().unwrap();
            if let Some((cur_key, mut moved)) = find_staged_ci(&guard.staged_files, &src) {
                guard.staged_files.remove(&cur_key);
                moved.dirty = true;
                guard.staged_files.insert(canonical_dst, moved);
            }
            return Ok(());
        }

        let src_meta = self.stat(&src)?;
        if let Ok(dst_meta) = self.stat(&canonical_dst) {
            if !replace_if_exists {
                return Err(VfsError::AlreadyExists(canonical_dst));
            }
            if dst_meta.is_dir {
                return Err(VfsError::IsDirectory(canonical_dst));
            }
            self.client
                .delete_file(&dst_meta.path)
                .map_err(map_transport_err)?;
        }

        self.client
            .move_entry(&src_meta.path, &canonical_dst)
            .map_err(map_transport_err)?;

        let mut guard = self.state.lock().unwrap();
        guard.read_cache.remove(&src_meta.path);
        guard.read_cache.remove(&canonical_dst);
        guard.dir_cache.clear();
        guard.devinfo_cache = None;
        Ok(())
    }

    fn list_dir_raw(&self, canonical_dir: &str) -> Result<Vec<NspireEntry>> {
        {
            let guard = self.state.lock().unwrap();
            if let Some(cached) = guard.dir_cache.get(canonical_dir) {
                if cached.fetched_at.elapsed() < DIR_CACHE_TTL {
                    return Ok(cached.entries.clone());
                }
            }
        }
        let entries = self
            .client
            .list_dir(canonical_dir)
            .map_err(map_transport_err)?;
        let mut guard = self.state.lock().unwrap();
        guard.dir_cache.insert(
            canonical_dir.to_string(),
            CachedDir {
                entries: entries.clone(),
                fetched_at: Instant::now(),
            },
        );
        Ok(entries)
    }

    fn resolve_existing_path(&self, normalized_path: &str) -> Result<String> {
        if normalized_path == "/" {
            return Ok("/".to_string());
        }
        let mut current = "/".to_string();
        for part in normalized_path.split('/').filter(|p| !p.is_empty()) {
            let entries = self.list_dir_raw(&current)?;
            let Some(found) = entries.into_iter().find(|e| e.name.eq_ignore_ascii_case(part)) else {
                return Err(VfsError::NotFound(normalized_path.to_string()));
            };
            current = join_path(&current, &found.name);
        }
        Ok(current)
    }
}

fn map_transport_err(err: TransportError) -> VfsError {
    match err {
        TransportError::NotFound(s) => VfsError::NotFound(s),
        TransportError::AlreadyExists(s) => VfsError::AlreadyExists(s),
        other => VfsError::Transport(other),
    }
}

fn find_staged_ci(
    map: &BTreeMap<String, StagedFile>,
    path: &str,
) -> Option<(String, StagedFile)> {
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(path))
        .map(|(k, v)| (k.clone(), v.clone()))
}

pub fn normalize_path(raw: &str) -> Result<String> {
    let replaced = raw.replace('\\', "/");
    if replaced.contains('\0') {
        return Err(VfsError::InvalidPath(raw.to_string()));
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(VfsError::InvalidPath(raw.to_string()));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{}", parts.join("/")))
    }
}

pub fn split_parent(normalized: &str) -> Result<(String, String)> {
    if normalized == "/" || !normalized.starts_with('/') {
        return Err(VfsError::InvalidPath(normalized.to_string()));
    }
    let idx = normalized.rfind('/').unwrap();
    let parent = if idx == 0 {
        "/".to_string()
    } else {
        normalized[..idx].to_string()
    };
    let name = normalized[idx + 1..].to_string();
    if name.is_empty() {
        return Err(VfsError::InvalidPath(normalized.to_string()));
    }
    Ok((parent, name))
}

pub fn join_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

pub fn is_noise_path(normalized: &str) -> bool {
    if normalized.contains(':') {
        return true;
    }
    for part in normalized.split('/').filter(|p| !p.is_empty()) {
        let lower = part.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "desktop.ini"
                | "thumbs.db"
                | "autorun.inf"
                | "folder.jpg"
                | "folder.gif"
                | "$recycle.bin"
                | "system volume information"
                | ".ds_store"
                | ".spotlight-v100"
                | ".fseventsd"
                | ".trashes"
                | ".xdg-volume-info"
                | ".directory"
                | "nspirelogs.zip"
        ) || lower.starts_with("._")
            || lower.starts_with(".trash-")
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_and_unix_paths() {
        assert_eq!(normalize_path("\\").unwrap(), "/");
        assert_eq!(normalize_path("").unwrap(), "/");
        assert_eq!(normalize_path("\\MyLib\\test.tns\\").unwrap(), "/MyLib/test.tns");
        assert!(normalize_path("/../etc").is_err());
    }

    #[test]
    fn splits_and_joins_paths() {
        assert_eq!(
            split_parent("/themes.csv").unwrap(),
            ("/".to_string(), "themes.csv".to_string())
        );
        assert_eq!(
            split_parent("/MyLib/a.tns").unwrap(),
            ("/MyLib".to_string(), "a.tns".to_string())
        );
        assert_eq!(join_path("/", "a.tns"), "/a.tns");
        assert_eq!(join_path("/MyLib", "a.tns"), "/MyLib/a.tns");
    }

    #[test]
    fn blocks_windows_explorer_noise_and_ads() {
        assert!(is_noise_path("/desktop.ini"));
        assert!(is_noise_path("/MyLib/Thumbs.db"));
        assert!(is_noise_path("/$RECYCLE.BIN/foo"));
        assert!(is_noise_path("/file.tns:Zone.Identifier"));
        assert!(!is_noise_path("/themes.csv"));
        assert!(!is_noise_path("/MyLib/prog.tns"));
    }
}
