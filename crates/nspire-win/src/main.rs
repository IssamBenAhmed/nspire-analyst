use std::collections::HashMap;
use std::ffi::c_void;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use nspire_transport::rpc::{read_frame, write_frame, RpcRequest, RpcResponse, DEFAULT_RPC_ADDR};
use nspire_transport::{NspireEntry, NspireEntryType, TransportConfig};
use nspire_vfs::{is_noise_path, normalize_path, NspireVfs, VfsError, VfsMeta};
use windows::Win32::Foundation::STATUS_END_OF_FILE;
use winfsp::filesystem::{
    DirBuffer, DirInfo, DirMarker, FileInfo, FileSecurity, FileSystemContext, OpenFileInfo,
    VolumeInfo, WideNameInfo,
};
use winfsp::host::{FileSystemHost, FineGuard, VolumeParams};
use winfsp::{FspError, Result as FspResult, U16CStr};

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const FSP_CLEANUP_DELETE: u32 = 0x01;

const STATUS_OBJECT_NAME_NOT_FOUND_RAW: i32 = 0xC000_0034_u32 as i32;
const STATUS_OBJECT_PATH_NOT_FOUND_RAW: i32 = 0xC000_003A_u32 as i32;
const STATUS_OBJECT_NAME_COLLISION_RAW: i32 = 0xC000_0035_u32 as i32;
const STATUS_DIRECTORY_NOT_EMPTY_RAW: i32 = 0xC000_0101_u32 as i32;
const STATUS_FILE_IS_A_DIRECTORY_RAW: i32 = 0xC000_00BA_u32 as i32;
const STATUS_NOT_A_DIRECTORY_RAW: i32 = 0xC000_0103_u32 as i32;

const WINDOWS_TICK: u64 = 10_000_000;
const SEC_TO_UNIX_EPOCH: u64 = 11_644_473_600;

fn unix_to_filetime(unix_secs: u64) -> u64 {
    if unix_secs == 0 {
        (1_700_000_000 + SEC_TO_UNIX_EPOCH) * WINDOWS_TICK
    } else {
        (unix_secs + SEC_TO_UNIX_EPOCH) * WINDOWS_TICK
    }
}

fn path_hash(path: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn meta_to_file_info(meta: &VfsMeta) -> FileInfo {
    let ft = unix_to_filetime(meta.date_unix);
    let alloc = if meta.is_dir {
        0
    } else {
        (meta.size + 4095) & !4095
    };
    FileInfo {
        file_attributes: if meta.is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_ARCHIVE
        },
        reparse_tag: 0,
        allocation_size: alloc,
        file_size: if meta.is_dir { 0 } else { meta.size },
        creation_time: ft,
        last_access_time: ft,
        last_write_time: ft,
        change_time: ft,
        index_number: path_hash(&meta.path),
        hard_links: 0,
        ea_size: 0,
    }
}

/// Nom normalise WinFsp : le chemin canonique du VFS (/MyLib/foo.tns)
/// converti en UTF-16 backslash (\MyLib\foo.tns) pour le cache de noms
/// case-insensible de WinFSP.
fn set_normalized_win_name(file_info: &mut OpenFileInfo, path: &str) {
    let win_path: Vec<u16> = path.replace('/', "\\").encode_utf16().collect();
    file_info.set_normalized_name(&win_path, Some('\\' as u16));
}

fn map_vfs_err(err: VfsError) -> FspError {
    match err {
        VfsError::NotFound(_) => FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND_RAW),
        VfsError::ParentNotFound(_) => FspError::NTSTATUS(STATUS_OBJECT_PATH_NOT_FOUND_RAW),
        VfsError::AlreadyExists(_) => FspError::NTSTATUS(STATUS_OBJECT_NAME_COLLISION_RAW),
        VfsError::IsDirectory(_) => FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW),
        VfsError::NotDirectory(_) => FspError::NTSTATUS(STATUS_NOT_A_DIRECTORY_RAW),
        VfsError::DirectoryNotEmpty(_) => FspError::NTSTATUS(STATUS_DIRECTORY_NOT_EMPTY_RAW),
        VfsError::InvalidPath(_) => FspError::IO(ErrorKind::InvalidInput),
        VfsError::Transport(e) => {
            eprintln!("[NspireDrive ERR] {e}");
            FspError::IO(ErrorKind::Other)
        }
    }
}

fn u16_to_path(s: &U16CStr) -> FspResult<String> {
    let raw = s.to_string_lossy();
    normalize_path(&raw).map_err(map_vfs_err)
}

struct HandleState {
    path: String,
    is_dir: bool,
    size: u64,
    date_unix: u64,
    write_buf: Option<Vec<u8>>,
    dirty: bool,
    delete_on_close: bool,
    // true si le fichier a ete supprime/renomme via un autre handle pendant
    // que celui-ci restait ouvert : interdit de commiter (anti-resurrection).
    unlinked: bool,
}

pub struct NspireFileContext {
    id: u64,
    state: Arc<Mutex<HandleState>>,
    dir_buffer: DirBuffer,
}

pub struct NspireWinFs {
    vfs: Arc<NspireVfs>,
    next_handle_id: AtomicU64,
    // Table partagee des handles ouverts : coherence lecture/dirty
    // inter-handles et propagation des renommages de sous-arbres.
    open_handles: Mutex<HashMap<u64, Arc<Mutex<HandleState>>>>,
}

impl NspireWinFs {
    pub fn new(vfs: Arc<NspireVfs>) -> Self {
        Self {
            vfs,
            next_handle_id: AtomicU64::new(1),
            open_handles: Mutex::new(HashMap::new()),
        }
    }

    /// Octets les plus recents pour ce chemin parmi les autres handles ouverts
    /// (dirty, pas unlinkes). None = aucun handle dirty, lire le VFS.
    fn live_dirty_bytes(&self, canonical_path: &str) -> Option<Vec<u8>> {
        let handles = self.open_handles.lock().unwrap();
        handles.values().find_map(|h| {
            let st = h.lock().unwrap();
            if st.dirty
                && !st.unlinked
                && !st.is_dir
                && st.path.eq_ignore_ascii_case(canonical_path)
            {
                st.write_buf.clone()
            } else {
                None
            }
        })
    }

    fn live_dirty_size(&self, canonical_path: &str) -> Option<u64> {
        let handles = self.open_handles.lock().unwrap();
        handles.values().find_map(|h| {
            let st = h.lock().unwrap();
            if st.dirty
                && !st.unlinked
                && !st.is_dir
                && st.path.eq_ignore_ascii_case(canonical_path)
            {
                Some(st.size)
            } else {
                None
            }
        })
    }

    /// Enregistre un handle ouvert dans la table partagee.
    fn register(&self, state: Arc<Mutex<HandleState>>) -> u64 {
        let id = self.next_handle_id.fetch_add(1, Ordering::SeqCst);
        self.open_handles.lock().unwrap().insert(id, state);
        id
    }

    fn unregister(&self, id: u64) {
        self.open_handles.lock().unwrap().remove(&id);
    }
}

impl FileSystemContext for NspireWinFs {
    type FileContext = NspireFileContext;

    fn get_security_by_name(
        &self,
        file_name: &U16CStr,
        _security_descriptor: Option<&mut [c_void]>,
        _reparse_point_resolver: impl FnOnce(&U16CStr) -> Option<FileSecurity>,
    ) -> FspResult<FileSecurity> {
        let path = u16_to_path(file_name)?;
        let meta = self.vfs.stat(&path).map_err(map_vfs_err)?;
        Ok(FileSecurity {
            reparse: false,
            sz_security_descriptor: 0,
            attributes: if meta.is_dir {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_ARCHIVE
            },
        })
    }

    fn open(
        &self,
        file_name: &U16CStr,
        create_options: u32,
        _granted_access: u32,
        file_info: &mut OpenFileInfo,
    ) -> FspResult<Self::FileContext> {
        let path = u16_to_path(file_name)?;
        let meta = self.vfs.stat(&path).map_err(map_vfs_err)?;

        if meta.is_dir && (create_options & FILE_NON_DIRECTORY_FILE) != 0 {
            return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW));
        }
        if !meta.is_dir && (create_options & FILE_DIRECTORY_FILE) != 0 {
            return Err(FspError::NTSTATUS(STATUS_NOT_A_DIRECTORY_RAW));
        }

        // Un autre handle ouvert peut avoir des donnees non commitees pour
        // ce fichier : exposer sa taille en direct.
        let live_size = self.live_dirty_size(&meta.path).unwrap_or(meta.size);
        let mut meta = meta;
        meta.size = live_size;

        *file_info.as_mut() = meta_to_file_info(&meta);
        set_normalized_win_name(file_info, &meta.path);

        let state = Arc::new(Mutex::new(HandleState {
            path: meta.path,
            is_dir: meta.is_dir,
            size: live_size,
            date_unix: meta.date_unix,
            write_buf: None,
            dirty: false,
            delete_on_close: false,
            unlinked: false,
        }));
        let id = self.register(state.clone());

        Ok(NspireFileContext {
            id,
            state,
            dir_buffer: DirBuffer::new(),
        })
    }

    fn close(&self, context: Self::FileContext) {
        self.unregister(context.id);
    }

    fn create(
        &self,
        file_name: &U16CStr,
        create_options: u32,
        _granted_access: u32,
        _file_attributes: u32,
        _security_descriptor: Option<&[c_void]>,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        _extra_buffer_is_reparse_point: bool,
        file_info: &mut OpenFileInfo,
    ) -> FspResult<Self::FileContext> {
        let path = u16_to_path(file_name)?;
        let is_dir = (create_options & FILE_DIRECTORY_FILE) != 0;
        let meta = if is_dir {
            self.vfs.create_dir(&path).map_err(map_vfs_err)?
        } else {
            self.vfs.create_file(&path).map_err(map_vfs_err)?
        };

        *file_info.as_mut() = meta_to_file_info(&meta);
        set_normalized_win_name(file_info, &meta.path);

        let state = Arc::new(Mutex::new(HandleState {
            path: meta.path,
            is_dir: meta.is_dir,
            size: meta.size,
            date_unix: meta.date_unix,
            write_buf: if is_dir { None } else { Some(Vec::new()) },
            dirty: !is_dir,
            delete_on_close: false,
            unlinked: false,
        }));
        let id = self.register(state.clone());

        Ok(NspireFileContext {
            id,
            state,
            dir_buffer: DirBuffer::new(),
        })
    }

    fn cleanup(&self, context: &Self::FileContext, _file_name: Option<&U16CStr>, flags: u32) {
        let (should_delete, path) = {
            let mut st = context.state.lock().unwrap();
            let del = st.delete_on_close || (flags & FSP_CLEANUP_DELETE) != 0;
            if del {
                st.unlinked = true;
                st.dirty = false;
                st.write_buf = None;
            }
            (del, st.path.clone())
        };

        if should_delete {
            // Marquer unlinked sur TOUS les autres handles ouverts partageant ce
            // chemin HORS du verrou context.state (evite le self-deadlock sur
            // context.id et toute inversion d'ordre open_handles <-> state).
            {
                let handles = self.open_handles.lock().unwrap();
                for (&id, h) in handles.iter() {
                    if id == context.id {
                        continue;
                    }
                    let mut other = h.lock().unwrap();
                    if other.path.eq_ignore_ascii_case(&path) {
                        other.unlinked = true;
                        other.dirty = false;
                    }
                }
            }
            if let Err(e) = self.vfs.delete_entry(&path) {
                eprintln!("[NspireDrive] echec suppression '{}': {e}", path);
            }
            return;
        }

        let mut st = context.state.lock().unwrap();

        // Anti-resurrection : le fichier a ete supprime/renomme via un autre
        // handle pendant que celui-ci restait ouvert. Ne JAMAIS commiter.
        if st.unlinked {
            st.write_buf = None;
            st.dirty = false;
            return;
        }

        if st.dirty && !st.is_dir {
            // Le fichier a pu etre supprime/renomme via un autre handle pendant
            // que celui-ci restait ouvert (supports_posix_unlink_rename) :
            // re-statuer AVANT stage_write (stat consulte l'overlay staged,
            // donc le check apres stage_write masquerait la suppression).
            if self.vfs.stat(&st.path).is_err() {
                st.dirty = false;
                st.write_buf = None;
                return;
            }
            if let Some(buf) = st.write_buf.take() {
                if let Err(e) = self.vfs.stage_write(&st.path, buf) {
                    eprintln!("[NspireDrive] echec stage_write '{}': {e}", st.path);
                } else if let Err(e) = self.vfs.commit_file(&st.path) {
                    eprintln!("[NspireDrive] echec commit_file '{}': {e}", st.path);
                }
            }
            st.dirty = false;
        }
    }

    fn flush(&self, context: Option<&Self::FileContext>, file_info: &mut FileInfo) -> FspResult<()> {
        let Some(ctx) = context else {
            return Ok(());
        };
        let mut st = ctx.state.lock().unwrap();
        // Anti-resurrection : meme garde que cleanup.
        if st.unlinked {
            st.write_buf = None;
            st.dirty = false;
            return Ok(());
        }
        if st.dirty && !st.is_dir {
            // Meme garde que cleanup : ne pas mettre en cache un chemin supprime/renomme.
            if self.vfs.stat(&st.path).is_err() {
                st.dirty = false;
                st.write_buf = None;
                return Ok(());
            }
            if let Some(buf) = st.write_buf.clone() {
                // Flush ne fait que stager en RAM (0 ms) : le commit USB unique
                // est effectue dans cleanup() a la fermeture du handle pour
                // eviter les uploads USB redondants sur chaque FlushFileBuffers.
                if let Err(e) = self.vfs.stage_write(&st.path, buf) {
                    if matches!(e, VfsError::InvalidPath(_)) {
                        st.write_buf = None;
                        st.dirty = false;
                    }
                    return Err(map_vfs_err(e));
                }
            }
        }
        let meta = VfsMeta {
            name: String::new(),
            path: st.path.clone(),
            is_dir: st.is_dir,
            size: st.size,
            date_unix: st.date_unix,
        };
        *file_info = meta_to_file_info(&meta);
        Ok(())
    }

    fn get_file_info(&self, context: &Self::FileContext, file_info: &mut FileInfo) -> FspResult<()> {
        let (path, is_dir, size, dirty, date_unix) = {
            let st = context.state.lock().unwrap();
            (st.path.clone(), st.is_dir, st.size, st.dirty, st.date_unix)
        };
        // Taille en direct si un autre handle a des donnees non commitees
        // (appele HORS du verrou context.state pour eviter le self-deadlock).
        let live_size = if is_dir || dirty {
            size
        } else {
            self.live_dirty_size(&path).unwrap_or(size)
        };
        let meta = VfsMeta {
            name: String::new(),
            path,
            is_dir,
            size: live_size,
            date_unix,
        };
        *file_info = meta_to_file_info(&meta);
        Ok(())
    }

    fn overwrite(
        &self,
        context: &Self::FileContext,
        _file_attributes: u32,
        _replace_file_attributes: bool,
        _allocation_size: u64,
        _extra_buffer: Option<&[u8]>,
        file_info: &mut FileInfo,
    ) -> FspResult<()> {
        let mut st = context.state.lock().unwrap();
        if st.is_dir {
            return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW));
        }
        st.write_buf = Some(Vec::new());
        st.size = 0;
        st.dirty = true;
        let meta = VfsMeta {
            name: String::new(),
            path: st.path.clone(),
            is_dir: false,
            size: 0,
            date_unix: st.date_unix,
        };
        *file_info = meta_to_file_info(&meta);
        Ok(())
    }

    fn read_directory(
        &self,
        context: &Self::FileContext,
        _pattern: Option<&U16CStr>,
        marker: DirMarker,
        buffer: &mut [u8],
    ) -> FspResult<u32> {
        let st = context.state.lock().unwrap();
        if !st.is_dir {
            return Err(FspError::NTSTATUS(STATUS_NOT_A_DIRECTORY_RAW));
        }
        let path = st.path.clone();
        let dir_meta = VfsMeta {
            name: ".".to_string(),
            path: path.clone(),
            is_dir: true,
            size: 0,
            date_unix: st.date_unix,
        };
        drop(st);

        if let Ok(lock) = context.dir_buffer.acquire(marker.is_none(), None) {
            let entries = self.vfs.list_dir(&path).map_err(map_vfs_err)?;

            let mut dot = DirInfo::<255>::new();
            *dot.file_info_mut() = meta_to_file_info(&dir_meta);
            dot.set_name(".")?;
            lock.write(&mut dot)?;

            let mut dotdot = DirInfo::<255>::new();
            *dotdot.file_info_mut() = meta_to_file_info(&dir_meta);
            dotdot.set_name("..")?;
            lock.write(&mut dotdot)?;

            for entry in entries {
                // Ne pas exposer les fichiers de bruit Windows (desktop.ini,
                // Thumbs.db, Zone.Identifier...) dans l'enumeration.
                if is_noise_path(&entry.path) {
                    continue;
                }
                let mut info = DirInfo::<255>::new();
                *info.file_info_mut() = meta_to_file_info(&entry);
                if info.set_name(&entry.name).is_ok() {
                    lock.write(&mut info)?;
                }
            }
        }

        Ok(context.dir_buffer.read(marker, buffer))
    }

    fn rename(
        &self,
        context: &Self::FileContext,
        file_name: &U16CStr,
        new_file_name: &U16CStr,
        replace_if_exists: bool,
    ) -> FspResult<()> {
        let src = u16_to_path(file_name)?;
        let dst = u16_to_path(new_file_name)?;
        if is_noise_path(&src) || is_noise_path(&dst) {
            return Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND_RAW));
        }

        // Ecrasement d'une cible existante : marquer unlinked sur tous les
        // handles ouverts pointant vers dst (sauf le handle source).
        if replace_if_exists && self.vfs.stat(&dst).is_ok() {
            let handles = self.open_handles.lock().unwrap();
            for h in handles.values() {
                let mut other = h.lock().unwrap();
                if other.path.eq_ignore_ascii_case(&dst) {
                    other.unlinked = true;
                    other.dirty = false;
                }
            }
        }

        self.vfs
            .rename(&src, &dst, replace_if_exists)
            .map_err(map_vfs_err)?;

        // Propager le nouveau chemin a TOUS les handles ouverts de src ou
        // d'un sous-arbre de src (insensible a la casse).
        {
            let handles = self.open_handles.lock().unwrap();
            for h in handles.values() {
                let mut other = h.lock().unwrap();
                let prefix = format!("{src}/");
                if other.path.eq_ignore_ascii_case(&src) {
                    other.path = dst.clone();
                } else if other.path.len() > prefix.len()
                    && other.path[..prefix.len()].eq_ignore_ascii_case(&prefix)
                {
                    other.path = format!("{dst}/{}", &other.path[prefix.len()..]);
                }
            }
        }

        let mut st = context.state.lock().unwrap();
        st.path = dst;
        Ok(())
    }

    fn set_basic_info(
        &self,
        context: &Self::FileContext,
        _file_attributes: u32,
        _creation_time: u64,
        _last_access_time: u64,
        _last_write_time: u64,
        _last_change_time: u64,
        file_info: &mut FileInfo,
    ) -> FspResult<()> {
        self.get_file_info(context, file_info)
    }

    fn set_delete(
        &self,
        context: &Self::FileContext,
        _file_name: &U16CStr,
        delete_file: bool,
    ) -> FspResult<()> {
        let mut st = context.state.lock().unwrap();
        if delete_file {
            self.vfs.check_can_delete(&st.path).map_err(map_vfs_err)?;
        }
        st.delete_on_close = delete_file;
        Ok(())
    }

    fn set_file_size(
        &self,
        context: &Self::FileContext,
        new_size: u64,
        set_allocation_size: bool,
        file_info: &mut FileInfo,
    ) -> FspResult<()> {
        let mut st = context.state.lock().unwrap();
        if st.is_dir {
            return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW));
        }
        if !set_allocation_size {
            if st.write_buf.is_none() {
                let existing = self.vfs.read_all(&st.path).map_err(map_vfs_err)?;
                st.write_buf = Some((*existing).clone());
            }
            if let Some(buf) = st.write_buf.as_mut() {
                buf.resize(new_size as usize, 0);
            }
            st.size = new_size;
            st.dirty = true;
        }
        let meta = VfsMeta {
            name: String::new(),
            path: st.path.clone(),
            is_dir: false,
            size: st.size,
            date_unix: st.date_unix,
        };
        *file_info = meta_to_file_info(&meta);
        if set_allocation_size {
            file_info.allocation_size = (new_size + 4095) & !4095;
        }
        Ok(())
    }

    fn read(&self, context: &Self::FileContext, buffer: &mut [u8], offset: u64) -> FspResult<u32> {
        let (path, local_buf) = {
            let st = context.state.lock().unwrap();
            if st.is_dir {
                return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW));
            }
            (st.path.clone(), st.write_buf.clone())
        };

        let bytes = if let Some(buf) = local_buf {
            Arc::new(buf)
        } else if let Some(live) = self.live_dirty_bytes(&path) {
            // Donnees non commitees d'un autre handle ouvert : les exposer.
            Arc::new(live)
        } else {
            self.vfs.read_all(&path).map_err(map_vfs_err)?
        };

        let start = offset as usize;
        if start >= bytes.len() {
            return Err(STATUS_END_OF_FILE.into());
        }
        let to_copy = usize::min(buffer.len(), bytes.len() - start);
        buffer[..to_copy].copy_from_slice(&bytes[start..start + to_copy]);
        Ok(to_copy as u32)
    }

    fn write(
        &self,
        context: &Self::FileContext,
        buffer: &[u8],
        offset: u64,
        write_to_eof: bool,
        constrained_io: bool,
        file_info: &mut FileInfo,
    ) -> FspResult<u32> {
        let mut st = context.state.lock().unwrap();
        if st.is_dir {
            return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY_RAW));
        }

        if st.write_buf.is_none() {
            let existing = match self.vfs.read_all(&st.path) {
                Ok(b) => (*b).clone(),
                Err(VfsError::NotFound(_)) => Vec::new(),
                Err(e) => return Err(map_vfs_err(e)),
            };
            st.write_buf = Some(existing);
        }

        let buf = st.write_buf.as_mut().unwrap();
        let pos = if write_to_eof {
            buf.len()
        } else {
            offset as usize
        };

        let written = if constrained_io {
            if pos >= buf.len() {
                0
            } else {
                let n = usize::min(buffer.len(), buf.len() - pos);
                buf[pos..pos + n].copy_from_slice(&buffer[..n]);
                n
            }
        } else {
            let end = pos + buffer.len();
            if end > buf.len() {
                buf.resize(end, 0);
            }
            buf[pos..end].copy_from_slice(buffer);
            buffer.len()
        };

        st.size = buf.len() as u64;
        st.dirty = true;

        let meta = VfsMeta {
            name: String::new(),
            path: st.path.clone(),
            is_dir: false,
            size: st.size,
            date_unix: st.date_unix,
        };
        *file_info = meta_to_file_info(&meta);
        Ok(written as u32)
    }

    fn get_volume_info(&self, out_volume_info: &mut VolumeInfo) -> FspResult<()> {
        // Hors-ligne : repondre IMMEDIATEMENT sans appeler le transport
        // (l'Explorateur interroge le volume en boucle).
        if !self.vfs.is_device_present() {
            out_volume_info.total_size = 96 * 1024 * 1024;
            out_volume_info.free_size = 78 * 1024 * 1024;
            out_volume_info.set_volume_label("TI-Nspire CX II CAS");
            return Ok(());
        }
        match self.vfs.volume_info_nonblocking() {
            Some(info) => {
                out_volume_info.total_size = info.storage_total;
                out_volume_info.free_size = info.storage_free;
                let label = if info.device_name.is_empty() {
                    "TI-Nspire CX II CAS"
                } else {
                    &info.device_name
                };
                out_volume_info.set_volume_label(label);
            }
            None => {
                out_volume_info.total_size = 96 * 1024 * 1024;
                out_volume_info.free_size = 78 * 1024 * 1024;
                out_volume_info.set_volume_label("TI-Nspire CX II CAS");
            }
        }
        Ok(())
    }
}

fn handle_rpc_request(vfs: &NspireVfs, req: RpcRequest) -> RpcResponse {
    match req {
        RpcRequest::Status => match vfs.client().device_info() {
            Ok(info) => RpcResponse::Status(info),
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::Ping { payload } => match vfs.client().echo_ping(payload) {
            Ok((echoed, rtt_us)) => RpcResponse::Pong { payload: echoed, rtt_us },
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::Screenshot => match vfs.client().screenshot_png() {
            Ok((width, height, png)) => RpcResponse::Screenshot { width, height, png },
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::SendKeys { steps } => match vfs.client().send_keys(steps) {
            Ok(()) => RpcResponse::OkEmpty,
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::ListDir { path } => match vfs.list_dir(&path) {
            Ok(entries) => {
                let out = entries
                    .into_iter()
                    .map(|m| NspireEntry {
                        name: m.name,
                        entry_type: if m.is_dir {
                            NspireEntryType::Directory
                        } else {
                            NspireEntryType::File
                        },
                        size: m.size,
                        date: m.date_unix,
                    })
                    .collect();
                RpcResponse::DirEntries(out)
            }
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::ReadFile { path } => match vfs.read_all(&path) {
            Ok(arc_bytes) => RpcResponse::Bytes((*arc_bytes).clone()),
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::WriteFile { path, data } => {
            if let Err(e) = vfs.stage_write(&path, data) {
                return RpcResponse::Error(e.to_string());
            }
            match vfs.commit_file(&path) {
                Ok(()) => RpcResponse::OkEmpty,
                Err(e) => RpcResponse::Error(e.to_string()),
            }
        }
        RpcRequest::DeleteEntry { path } => match vfs.delete_entry(&path) {
            Ok(()) => RpcResponse::OkEmpty,
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::CreateDir { path } => match vfs.create_dir(&path) {
            Ok(_) => RpcResponse::OkEmpty,
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::MoveEntry { src, dst, replace } => match vfs.rename(&src, &dst, replace) {
            Ok(()) => RpcResponse::OkEmpty,
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::RawService {
            sid,
            payload,
            expect_reply,
        } => match vfs.client().raw_service(sid, payload, expect_reply) {
            Ok(bytes) => RpcResponse::Bytes(bytes),
            Err(e) => RpcResponse::Error(e.to_string()),
        },
        RpcRequest::InvalidateCache => {
            vfs.invalidate_all();
            RpcResponse::OkEmpty
        }
    }
}

fn handle_rpc_client(vfs: Arc<NspireVfs>, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(320)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(320)));
    if let Ok(req_bytes) = read_frame(&mut stream) {
        let resp = match RpcRequest::decode(&req_bytes) {
            Ok(req) => handle_rpc_request(&vfs, req),
            Err(e) => RpcResponse::Error(format!("requete RPC invalide: {e}")),
        };
        let _ = write_frame(&mut stream, &resp.encode());
    }
}

fn start_rpc_server(vfs: Arc<NspireVfs>) {
    match TcpListener::bind(DEFAULT_RPC_ADDR) {
        Ok(listener) => {
            println!("[OK] Serveur de controle unifie actif sur {DEFAULT_RPC_ADDR} (partage USB avec N:\\)");
            thread::Builder::new()
                .name("nspire-rpc-server".to_string())
                .spawn(move || {
                    for incoming in listener.incoming().flatten() {
                        let v = Arc::clone(&vfs);
                        thread::spawn(move || handle_rpc_client(v, incoming));
                    }
                })
                .expect("impossible de lancer nspire-rpc-server");
        }
        Err(e) => {
            eprintln!("[WARN] Impossible d'ouvrir le port RPC {DEFAULT_RPC_ADDR}: {e}");
        }
    }
}

fn main() {
    let mount_point = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "N:".to_string());

    let _init = winfsp::winfsp_init_or_die();
    println!("=== NspireDrive Windows Mount ({mount_point}) ===");

    let vfs = Arc::new(NspireVfs::new(TransportConfig::default()));

    let mut params = VolumeParams::new();
    params
        .sector_size(512)
        .sectors_per_allocation_unit(8)
        .max_component_length(239)
        .volume_serial_number(0x0094_1A9E)
        .filesystem_name("NspireFS")
        .irp_timeout(90_000)
        .irp_capacity(200)
        .file_info_timeout(2000)
        .dir_info_timeout(2000)
        .volume_info_timeout(5000)
        .case_sensitive_search(false)
        .case_preserved_names(true)
        .unicode_on_disk(true)
        .post_cleanup_when_modified_only(true)
        .flush_and_purge_on_cleanup(true)
        .no_reparse_points_dir_check(true)
        .supports_posix_unlink_rename(true);

    let fs = NspireWinFs::new(vfs.clone());
    let mut host = FileSystemHost::<NspireWinFs, FineGuard>::new(params, fs)
        .expect("impossible de creer FileSystemHost WinFsp");

    host.mount(&mount_point)
        .unwrap_or_else(|e| panic!("impossible de monter sur {mount_point}: {e:?}"));
    host.start().expect("impossible de demarrer le dispatcher WinFsp");

    start_rpc_server(vfs.clone());

    println!("[OK] Lecteur monte sur {mount_point}\\ ! Ouvre l'Explorateur Windows. (Ctrl+C pour demonter)");

    // Infos de connexion APRES le montage : jamais bloquer avant start().
    if vfs.is_device_present() {
        match vfs.volume_info() {
            Ok(info) => println!(
                "[OK] Connecte a '{}' (OS {}, ID {}, {} / {} octets libres)",
                info.device_name,
                info.os_version,
                info.electronic_id,
                info.storage_free,
                info.storage_total
            ),
            Err(e) => println!("[WARN] Calculatrice detectee mais session non etablie ({e})"),
        }
    } else {
        println!("[INFO] Aucune calculatrice branchee — lecteur monte en attente de connexion a chaud");
    }

    let running = Arc::new(AtomicBool::new(true));
    let r = Arc::clone(&running);
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    })
    .expect("impossible d'installer le handler Ctrl+C");

    while running.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(200));
    }

    println!("\n[INFO] Demontage propre de {mount_point}\\...");
    host.unmount();
    host.stop();
}
