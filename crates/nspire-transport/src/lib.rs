use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::MaybeUninit;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub mod keys;
pub mod rpc;

use rusb::{DeviceHandle, GlobalContext, UsbContext};
use thiserror::Error;

const TI_VID: u16 = 0x0451;
const TI_PID_CX1: u16 = 0xE012;
const TI_PID_CX2: u16 = 0xE022;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NspireEntryType {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NspireEntry {
    pub name: String,
    pub entry_type: NspireEntryType,
    pub size: u64,
    pub date: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NspireDeviceInfo {
    pub storage_free: u64,
    pub storage_total: u64,
    pub ram_free: u64,
    pub ram_total: u64,
    pub os_version: String,
    pub boot1_version: String,
    pub boot2_version: String,
    pub device_name: String,
    pub electronic_id: String,
    pub hw_type: u32,
    pub clock_speed: u8,
    pub battery_status: u32,
    pub is_charging: bool,
    pub lcd_width: u16,
    pub lcd_height: u16,
    pub lcd_bpp: u8,
    pub runlevel: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransportConfig {
    pub packet_size: u32,
    pub read_packet_size: u32,
    pub ack_timeout_ms: u32,
    pub handshake_timeout_ms: u32,
    pub ack_retries: u32,
    pub file_attempts: u32,
    pub service_settle_ms: u64,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            packet_size: 1440,
            read_packet_size: 1440,
            ack_timeout_ms: 1500,
            handshake_timeout_ms: 5000,
            ack_retries: 8,
            file_attempts: 3,
            service_settle_ms: 20,
        }
    }
}

impl TransportConfig {
    // apply_env supprime : la config CX II passe desormais par handle via
    // nspire_cx2_set_config (std::env::set_var est thread-unsafe et les
    // variables d'environnement s'appliquaient a tous les handles).
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("aucune calculatrice TI-Nspire detectee sur USB")]
    DeviceNotFound,
    #[error("erreur USB: {0}")]
    Usb(String),
    #[error("erreur protocole Nspire ({code}): {message}")]
    Protocol { code: i32, message: String },
    #[error("entree introuvable: {0}")]
    NotFound(String),
    #[error("l'entree existe deja: {0}")]
    AlreadyExists(String),
    #[error("chemin invalide (nul byte)")]
    InvalidPath,
    #[error("taille invalide ({0} octets)")]
    SizeTooLarge(u64),
    #[error("thread transport interrompu")]
    WorkerStopped,
    #[error("commande transport timeout (worker toujours actif)")]
    OpTimedOut,
}

pub type Result<T> = std::result::Result<T, TransportError>;

/// Garde RAII : applique read_packet_size sur le handle pendant la duree de
/// la lecture, restaure packet_size au drop. Remplace la mutation de
/// std::env (thread-unsafe) de l'ancien PacketSizeOverride.
struct HandlePacketSizeGuard {
    handle: *mut libnspire_sys::nspire_handle_t,
    restore: u32,
}

impl HandlePacketSizeGuard {
    fn for_read(handle: *mut libnspire_sys::nspire_handle_t, config: &TransportConfig) -> Self {
        unsafe { libnspire_sys::nspire_cx2_set_packet_size(handle, config.read_packet_size) };
        Self {
            handle,
            restore: config.packet_size,
        }
    }
}

impl Drop for HandlePacketSizeGuard {
    fn drop(&mut self) {
        unsafe { libnspire_sys::nspire_cx2_set_packet_size(self.handle, self.restore) };
    }
}

struct NspireSession {
    handle: *mut libnspire_sys::nspire_handle_t,
    _usb: DeviceHandle<GlobalContext>,
}

impl Drop for NspireSession {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                libnspire_sys::nspire_free(self.handle);
                self.handle = ptr::null_mut();
            }
        }
    }
}

enum Command {
    Ping(mpsc::Sender<Result<()>>),
    DeviceInfo(mpsc::Sender<Result<NspireDeviceInfo>>),
    ListDir {
        path: String,
        reply: mpsc::Sender<Result<Vec<NspireEntry>>>,
    },
    Stat {
        path: String,
        reply: mpsc::Sender<Result<NspireEntry>>,
    },
    ReadFile {
        path: String,
        reply: mpsc::Sender<Result<Vec<u8>>>,
    },
    WriteFile {
        path: String,
        data: Vec<u8>,
        reply: mpsc::Sender<Result<()>>,
    },
    CreateDir {
        path: String,
        reply: mpsc::Sender<Result<()>>,
    },
    DeleteFile {
        path: String,
        reply: mpsc::Sender<Result<()>>,
    },
    DeleteDir {
        path: String,
        reply: mpsc::Sender<Result<()>>,
    },
    MoveEntry {
        src: String,
        dst: String,
        reply: mpsc::Sender<Result<()>>,
    },
    Screenshot(mpsc::Sender<Result<(u16, u16, Vec<u8>)>>),
    SendKeys {
        steps: Vec<(u32, u64)>,
        reply: mpsc::Sender<Result<()>>,
    },
    Echo {
        payload: Vec<u8>,
        reply: mpsc::Sender<Result<(Vec<u8>, u64)>>,
    },
    RawService {
        sid: u16,
        payload: Vec<u8>,
        expect_reply: bool,
        reply: mpsc::Sender<Result<Vec<u8>>>,
    },
    Shutdown,
}

pub struct NspireClient {
    tx: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
    // Positionne apres un timeout de commande : le worker est vivant mais
    // bloque (device fantome). Faire echouer immediatement les commandes
    // suivantes au lieu de les empiler derriere l'operation fantome.
    orphaned: AtomicBool,
    busy: Arc<AtomicBool>,
}

impl NspireClient {
    pub fn start(config: TransportConfig) -> Self {
        let (tx, rx) = mpsc::channel::<Command>();
        let busy = Arc::new(AtomicBool::new(false));
        let busy_worker = Arc::clone(&busy);
        let worker = thread::Builder::new()
            .name("nspire-usb-worker".to_string())
            .spawn(move || worker_loop(config, rx, busy_worker))
            .expect("impossible de demarrer le thread nspire-usb-worker");

        Self {
            tx,
            worker: Some(worker),
            orphaned: AtomicBool::new(false),
            busy,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn call<T>(&self, make_cmd: impl FnOnce(mpsc::Sender<Result<T>>) -> Command) -> Result<T> {
        self.call_timeout(Duration::from_secs(30), make_cmd)
    }

    fn call_timeout<T>(
        &self,
        timeout: Duration,
        make_cmd: impl FnOnce(mpsc::Sender<Result<T>>) -> Command,
    ) -> Result<T> {
        if self.orphaned.load(Ordering::SeqCst) {
            if !self.busy.load(Ordering::SeqCst) {
                // Auto-guerison : le thread USB a fini son appel bloque (ex. sortie
                // d'une app Ndless plein ecran ou reconnexion du cable).
                self.orphaned.store(false, Ordering::SeqCst);
            } else {
                return Err(TransportError::OpTimedOut);
            }
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(make_cmd(reply_tx))
            .map_err(|_| TransportError::WorkerStopped)?;
        // 60 s : couvre le pire cas assureReady passif (10 x handshakeTimeoutMs = 50 s).
        // Sans calculatrice, le worker peut rester bloque dans libusb : sans ce
        // timeout, le montage N:\ gelait au lieu de monter "pret pour connexion a chaud".
        match reply_rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(_) => {
                // Le worker vit toujours : l'erreur WorkerStopped etait mensongere.
                self.orphaned.store(true, Ordering::SeqCst);
                Err(TransportError::OpTimedOut)
            }
        }
    }

    pub fn ping(&self) -> Result<()> {
        self.call(Command::Ping)
    }

    /// Presence USB sans ouvrir de session ni bloquer : enumeration rusb
    /// directe (VID 0x0451, PID E012/E022). Sert au mode hors-ligne.
    pub fn device_present(&self) -> bool {
        let ctx = GlobalContext::default();
        ctx.devices().map(|ds| {
            ds.iter().any(|d| {
                d.device_descriptor()
                    .map(|dd| {
                        dd.vendor_id() == TI_VID
                            && matches!(dd.product_id(), TI_PID_CX1 | TI_PID_CX2)
                    })
                    .unwrap_or(false)
            })
        }).unwrap_or(false)
    }

    pub fn device_info(&self) -> Result<NspireDeviceInfo> {
        self.call(Command::DeviceInfo)
    }

    pub fn list_dir(&self, path: impl Into<String>) -> Result<Vec<NspireEntry>> {
        let path = path.into();
        self.call(|reply| Command::ListDir { path, reply })
    }

    pub fn stat(&self, path: impl Into<String>) -> Result<NspireEntry> {
        let path = path.into();
        self.call(|reply| Command::Stat { path, reply })
    }

    pub fn read_file(&self, path: impl Into<String>) -> Result<Vec<u8>> {
        let path = path.into();
        self.call_timeout(Duration::from_secs(300), |reply| Command::ReadFile { path, reply })
    }

    pub fn write_file(&self, path: impl Into<String>, data: Vec<u8>) -> Result<()> {
        let path = path.into();
        // Timeout dimensionne sur la charge : ~50 Ko/s de debit estimate CX II,
        // plus la marge assureReady (50 s au defaut).
        let timeout = Duration::from_secs(60 + (data.len() as u64) / 50_000);
        self.call_timeout(timeout, |reply| Command::WriteFile { path, data, reply })
    }

    pub fn create_dir(&self, path: impl Into<String>) -> Result<()> {
        let path = path.into();
        self.call(|reply| Command::CreateDir { path, reply })
    }

    pub fn delete_file(&self, path: impl Into<String>) -> Result<()> {
        let path = path.into();
        self.call(|reply| Command::DeleteFile { path, reply })
    }

    pub fn delete_dir(&self, path: impl Into<String>) -> Result<()> {
        let path = path.into();
        self.call(|reply| Command::DeleteDir { path, reply })
    }

    pub fn move_entry(&self, src: impl Into<String>, dst: impl Into<String>) -> Result<()> {
        let src = src.into();
        let dst = dst.into();
        self.call(|reply| Command::MoveEntry { src, dst, reply })
    }

    pub fn screenshot_png(&self) -> Result<(u16, u16, Vec<u8>)> {
        self.call(Command::Screenshot)
    }

    pub fn send_keys(&self, steps: Vec<(u32, u64)>) -> Result<()> {
        let extra_ms: u64 = steps.iter().map(|(_, d)| *d).sum();
        let timeout = Duration::from_secs(60) + Duration::from_millis(extra_ms + 5000);
        self.call_timeout(timeout, |reply| Command::SendKeys { steps, reply })
    }

    pub fn echo_ping(&self, payload: Vec<u8>) -> Result<(Vec<u8>, u64)> {
        self.call(|reply| Command::Echo { payload, reply })
    }

    pub fn raw_service(&self, sid: u16, payload: Vec<u8>, expect_reply: bool) -> Result<Vec<u8>> {
        self.call(|reply| Command::RawService {
            sid,
            payload,
            expect_reply,
            reply,
        })
    }
}

impl Drop for NspireClient {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn c_buf_to_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn to_cstring(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| TransportError::InvalidPath)
}

fn nspire_err(code: c_int, context: &str) -> TransportError {
    let abs_code = code.abs();
    let msg = unsafe {
        let p = libnspire_sys::nspire_strerror(code);
        if p.is_null() {
            format!("code {code}")
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    };
    match abs_code {
        libnspire_sys::NSPIRE_ERR_NONEXIST => TransportError::NotFound(context.to_string()),
        libnspire_sys::NSPIRE_ERR_EXISTS => TransportError::AlreadyExists(context.to_string()),
        libnspire_sys::NSPIRE_ERR_NODEVICE => TransportError::DeviceNotFound,
        _ => TransportError::Protocol {
            code,
            message: format!("{msg} ({context})"),
        },
    }
}

fn check(code: c_int, context: &str) -> Result<()> {
    if code == libnspire_sys::NSPIRE_ERR_SUCCESS {
        Ok(())
    } else {
        Err(nspire_err(code, context))
    }
}

fn open_session(config: &TransportConfig, reset_usb: bool) -> Result<NspireSession> {
    let ctx = GlobalContext::default();
    let devices = ctx.devices().map_err(|e| TransportError::Usb(e.to_string()))?;
    for device in devices.iter() {
        let descriptor = device
            .device_descriptor()
            .map_err(|e| TransportError::Usb(e.to_string()))?;
        if descriptor.vendor_id() == TI_VID
            && matches!(descriptor.product_id(), TI_PID_CX1 | TI_PID_CX2)
        {
            let is_cx2 = descriptor.product_id() == TI_PID_CX2;
            let usb_handle = device
                .open()
                .map_err(|e| TransportError::Usb(e.to_string()))?;
            if reset_usb {
                let _ = usb_handle.reset();
                thread::sleep(Duration::from_millis(150));
            }
            let raw_usb = usb_handle.as_raw();

            let configure = |h: *mut libnspire_sys::nspire_handle_t| unsafe {
                // Config CX II par handle : std::env::set_var thread-unsafe
                // evite. recv_retries borne a 3 (3 x 5 s max en recv).
                libnspire_sys::nspire_cx2_set_config(
                    h,
                    config.packet_size,
                    config.ack_timeout_ms,
                    config.handshake_timeout_ms,
                    config.ack_retries,
                    10,
                )
            };

            let mut raw_nspire: *mut libnspire_sys::nspire_handle_t = ptr::null_mut();
            let ret = unsafe { libnspire_sys::nspire_init(&mut raw_nspire, raw_usb, is_cx2) };
            if ret != libnspire_sys::NSPIRE_ERR_SUCCESS
                || raw_nspire.is_null()
            {
                // -8 BUSY : le 1er paquet CSP rebondit parfois sur une
                // session NNSE encore ouverte. Reset USB puis 2e essai.
                if ret.saturating_abs() == libnspire_sys::NSPIRE_ERR_BUSY {
                    let _ = usb_handle.reset();
                    let mut raw_retry: *mut libnspire_sys::nspire_handle_t = ptr::null_mut();
                    let ret2 =
                        unsafe { libnspire_sys::nspire_init(&mut raw_retry, raw_usb, is_cx2) };
                    if ret2 == libnspire_sys::NSPIRE_ERR_SUCCESS && !raw_retry.is_null() {
                        configure(raw_retry);
                        return Ok(NspireSession {
                            handle: raw_retry,
                            _usb: usb_handle,
                        });
                    }
                }
                return Err(nspire_err(ret, "nspire_init"));
            }
            configure(raw_nspire);
            return Ok(NspireSession {
                handle: raw_nspire,
                _usb: usb_handle,
            });
        }
    }
    Err(TransportError::DeviceNotFound)
}

fn settle(config: TransportConfig) {
    if config.service_settle_ms > 0 {
        thread::sleep(Duration::from_millis(config.service_settle_ms));
    }
}

fn is_connection_error(err: &TransportError) -> bool {
    match err {
        TransportError::DeviceNotFound | TransportError::Usb(_) => true,
        TransportError::Protocol { code, .. } => matches!(
            code.abs(),
            libnspire_sys::NSPIRE_ERR_TIMEOUT
                | libnspire_sys::NSPIRE_ERR_LIBUSB
                | libnspire_sys::NSPIRE_ERR_NODEVICE
                | libnspire_sys::NSPIRE_ERR_BUSY
        ),
        _ => false,
    }
}

// Pour les ecritures : rejouer seulement sur une erreur qui garantit que la
// commande n'a jamais atteint la calculatrice. TIMEOUT/BUSY couvrent aussi
// l'ACK perdu apres reception : rejouer entrelacerait deux streams sur le
// meme service (fichier corrompu cote calculatrice).
fn is_reconnect_safe_error(err: &TransportError) -> bool {
    match err {
        TransportError::DeviceNotFound | TransportError::Usb(_) => true,
        TransportError::Protocol { code, .. } => matches!(
            code.abs(),
            libnspire_sys::NSPIRE_ERR_LIBUSB | libnspire_sys::NSPIRE_ERR_NODEVICE
        ),
        _ => false,
    }
}

fn with_session<T>(
    session: &mut Option<NspireSession>,
    config: TransportConfig,
    retry_on_disconnect: bool,
    mut op: impl FnMut(*mut libnspire_sys::nspire_handle_t) -> Result<T>,
) -> Result<T> {
    let max_tries = if retry_on_disconnect { 2 } else { 1 };
    let mut last_err = None;

    for attempt in 0..max_tries {
        if session.is_none() {
            match open_session(&config, attempt > 0) {
                Ok(s) => *session = Some(s),
                Err(e) => {
                    last_err = Some(e);
                    continue;
                }
            }
        }

        let handle = session.as_ref().expect("session initialised").handle;
        let res = op(handle);
        settle(config);

        match res {
            Ok(v) => return Ok(v),
            Err(e) if attempt + 1 < max_tries && is_connection_error(&e) => {
                *session = None;
                last_err = Some(e);
            }
            Err(e) => {
                if is_connection_error(&e) {
                    *session = None;
                }
                return Err(e);
            }
        }
    }

    Err(last_err.unwrap_or(TransportError::DeviceNotFound))
}

fn item_to_entry(item: &libnspire_sys::nspire_dir_item) -> NspireEntry {
    let entry_type = if item.type_ == libnspire_sys::NSPIRE_DIR {
        NspireEntryType::Directory
    } else {
        NspireEntryType::File
    };
    NspireEntry {
        name: c_buf_to_string(&item.name),
        entry_type,
        size: item.size,
        date: item.date,
    }
}

fn worker_loop(config: TransportConfig, rx: mpsc::Receiver<Command>, busy: Arc<AtomicBool>) {
    let mut session: Option<NspireSession> = None;

    while let Ok(cmd) = rx.recv() {
        struct BusyGuard<'a>(&'a AtomicBool);
        impl<'a> Drop for BusyGuard<'a> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        busy.store(true, Ordering::SeqCst);
        let _busy_guard = BusyGuard(&busy);
        match cmd {
            Command::Shutdown => break,
            Command::Ping(reply) => {
                let res = with_session(&mut session, config, true, |h| {
                    let mut info = MaybeUninit::<libnspire_sys::nspire_devinfo>::uninit();
                    let ret = unsafe { libnspire_sys::nspire_device_info(h, info.as_mut_ptr()) };
                    check(ret, "ping/device_info")
                });
                let _ = reply.send(res);
            }
            Command::DeviceInfo(reply) => {
                let res = with_session(&mut session, config, true, |h| {
                    let mut info = MaybeUninit::<libnspire_sys::nspire_devinfo>::uninit();
                    let ret = unsafe { libnspire_sys::nspire_device_info(h, info.as_mut_ptr()) };
                    check(ret, "nspire_device_info")?;
                    let info = unsafe { info.assume_init() };
                    let os_ver = &info.versions[0];
                    let b1_ver = &info.versions[1];
                    let b2_ver = &info.versions[2];
                    Ok(NspireDeviceInfo {
                        storage_free: info.storage.free,
                        storage_total: info.storage.total,
                        ram_free: info.ram.free,
                        ram_total: info.ram.total,
                        os_version: format!("{}.{}.{}.{}", os_ver.major, os_ver.minor / 10, os_ver.minor % 10, os_ver.build),
                        boot1_version: format!("{}.{}.{}.{}", b1_ver.major, b1_ver.minor / 10, b1_ver.minor % 10, b1_ver.build),
                        boot2_version: format!("{}.{}.{}.{}", b2_ver.major, b2_ver.minor / 10, b2_ver.minor % 10, b2_ver.build),
                        device_name: c_buf_to_string(&info.device_name),
                        electronic_id: c_buf_to_string(&info.electronic_id),
                        hw_type: info.hw_type as u32,
                        clock_speed: info.clock_speed,
                        battery_status: info.batt.status as u32,
                        is_charging: info.batt.is_charging != 0,
                        lcd_width: info.lcd.width,
                        lcd_height: info.lcd.height,
                        lcd_bpp: info.lcd.bbp,
                        runlevel: info.runlevel as u32,
                    })
                });
                let _ = reply.send(res);
            }
            Command::ListDir { path, reply } => {
                let res = (|| -> Result<Vec<NspireEntry>> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let mut dir_info: *mut libnspire_sys::nspire_dir_info = ptr::null_mut();
                        let ret = unsafe {
                            libnspire_sys::nspire_dirlist(h, c_path.as_ptr(), &mut dir_info)
                        };
                        check(ret, &path)?;
                        if dir_info.is_null() {
                            return Ok(Vec::new());
                        }
                        let entries = unsafe {
                            let count = (*dir_info).num as usize;
                            let items_ptr = (*dir_info).items.as_ptr();
                            let mut out = Vec::with_capacity(count);
                            for i in 0..count {
                                out.push(item_to_entry(&*items_ptr.add(i)));
                            }
                            libnspire_sys::nspire_dirlist_free(dir_info);
                            out
                        };
                        Ok(entries)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::Stat { path, reply } => {
                let res = (|| -> Result<NspireEntry> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let mut item = MaybeUninit::<libnspire_sys::nspire_dir_item>::uninit();
                        let ret = unsafe {
                            libnspire_sys::nspire_attr(h, c_path.as_ptr(), item.as_mut_ptr())
                        };
                        check(ret, &path)?;
                        let item = unsafe { item.assume_init() };
                        Ok(item_to_entry(&item))
                    })
                })();
                let _ = reply.send(res);
            }
            Command::ReadFile { path, reply } => {
                let res = (|| -> Result<Vec<u8>> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let mut item = MaybeUninit::<libnspire_sys::nspire_dir_item>::uninit();
                        let ret = unsafe {
                            libnspire_sys::nspire_attr(h, c_path.as_ptr(), item.as_mut_ptr())
                        };
                        check(ret, &path)?;
                        let size = unsafe { item.assume_init() }.size as usize;
                        let mut buf = vec![0u8; size];
                        let mut read_bytes: usize = 0;
                        let _packet_override = HandlePacketSizeGuard::for_read(h, &config);
                        let ret = unsafe {
                            libnspire_sys::nspire_file_read(
                                h,
                                c_path.as_ptr(),
                                buf.as_mut_ptr().cast::<c_void>(),
                                buf.len(),
                                &mut read_bytes,
                                None,
                                ptr::null_mut(),
                            )
                        };
                        check(ret, &path)?;
                        buf.truncate(read_bytes);
                        Ok(buf)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::WriteFile { path, data, reply } => {
                if data.len() > u32::MAX as usize {
                    let _ = reply.send(Err(TransportError::SizeTooLarge(data.len() as u64)));
                    continue;
                }
                let res = (|| -> Result<()> {
                    let c_path = to_cstring(&path)?;
                    let attempts = config.file_attempts.max(1);
                    let mut final_res = Ok(());
                    for attempt in 1..=attempts {
                        let r = with_session(&mut session, config, false, |h| {
                            let data_ptr = if data.is_empty() {
                                ptr::null()
                            } else {
                                data.as_ptr().cast::<c_void>()
                            };
                            let ret = unsafe {
                                libnspire_sys::nspire_file_write(
                                    h,
                                    c_path.as_ptr(),
                                    data_ptr,
                                    data.len(),
                                    None,
                                    ptr::null_mut(),
                                )
                            };
                            check(ret, &path)
                        });
                        match r {
                            Ok(()) => {
                                final_res = Ok(());
                                break;
                            }
                            Err(e) if attempt < attempts && is_reconnect_safe_error(&e) => {
                                session = None;
                                final_res = Err(e);
                            }
                            Err(e) => {
                                final_res = Err(e);
                                break;
                            }
                        }
                    }
                    final_res
                })();
                let _ = reply.send(res);
            }
            Command::CreateDir { path, reply } => {
                let res = (|| -> Result<()> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let ret = unsafe { libnspire_sys::nspire_dir_create(h, c_path.as_ptr()) };
                        check(ret, &path)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::DeleteFile { path, reply } => {
                let res = (|| -> Result<()> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let ret = unsafe { libnspire_sys::nspire_file_delete(h, c_path.as_ptr()) };
                        check(ret, &path)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::DeleteDir { path, reply } => {
                let res = (|| -> Result<()> {
                    let c_path = to_cstring(&path)?;
                    with_session(&mut session, config, true, |h| {
                        let ret = unsafe { libnspire_sys::nspire_dir_delete(h, c_path.as_ptr()) };
                        check(ret, &path)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::MoveEntry { src, dst, reply } => {
                let res = (|| -> Result<()> {
                    let c_src = to_cstring(&src)?;
                    let c_dst = to_cstring(&dst)?;
                    with_session(&mut session, config, true, |h| {
                        let ret = unsafe {
                            libnspire_sys::nspire_file_move(h, c_src.as_ptr(), c_dst.as_ptr())
                        };
                        check(ret, &src)
                    })
                })();
                let _ = reply.send(res);
            }
            Command::Screenshot(reply) => {
                let res = with_session(&mut session, config, true, |h| {
                    let mut img_ptr: *mut libnspire_sys::nspire_image = ptr::null_mut();
                    let _packet_override = HandlePacketSizeGuard::for_read(h, &config);
                    let ret = unsafe { libnspire_sys::nspire_screenshot(h, &mut img_ptr) };
                    check(ret, "nspire_screenshot")?;
                    if img_ptr.is_null() {
                        return Err(TransportError::Protocol {
                            code: -1,
                            message: "nspire_screenshot null image".to_string(),
                        });
                    }
                    let (w, h_px, png) = unsafe {
                        let w = (*img_ptr).width;
                        let h_px = (*img_ptr).height;
                        let rgb_len = (w as usize) * (h_px as usize) * 3;
                        let rgb = slice::from_raw_parts((*img_ptr).data.as_ptr(), rgb_len);
                        let png = keys::encode_rgb24_png(w, h_px, rgb);
                        libnspire_sys::nspire_image_free(img_ptr);
                        (w, h_px, png)
                    };
                    Ok((w, h_px, png))
                });
                let _ = reply.send(res);
            }
            Command::SendKeys { steps, reply } => {
                let res = with_session(&mut session, config, true, |h| {
                    for (code, delay_ms) in &steps {
                        let ret = unsafe { libnspire_sys::nspire_send_key(h, *code) };
                        check(ret, "nspire_send_key")?;
                        if *delay_ms > 0 {
                            thread::sleep(Duration::from_millis(*delay_ms));
                        }
                    }
                    Ok(())
                });
                let _ = reply.send(res);
            }
            Command::Echo { payload, reply } => {
                let res = with_session(&mut session, config, true, |h| {
                    let tx = if payload.is_empty() {
                        b"NSPIRE_PING".to_vec()
                    } else {
                        payload.clone()
                    };
                    let mut rx_buf = vec![0u8; 1444];
                    let mut rx_len: usize = 0;
                    let t0 = Instant::now();
                    let ret = unsafe {
                        libnspire_sys::nspire_echo(
                            h,
                            tx.as_ptr().cast::<c_void>(),
                            tx.len(),
                            rx_buf.as_mut_ptr().cast::<c_void>(),
                            rx_buf.len(),
                            &mut rx_len,
                        )
                    };
                    let rtt_us = t0.elapsed().as_micros() as u64;
                    check(ret, "nspire_echo")?;
                    rx_buf.truncate(rx_len);
                    Ok((rx_buf, rtt_us))
                });
                let _ = reply.send(res);
            }
            Command::RawService {
                sid,
                payload,
                expect_reply,
                reply,
            } => {
                let res = with_session(&mut session, config, true, |h| {
                    let tx_ptr = if payload.is_empty() {
                        ptr::null()
                    } else {
                        payload.as_ptr().cast::<c_void>()
                    };
                    let mut rx_buf = if expect_reply {
                        vec![0u8; 1444]
                    } else {
                        Vec::new()
                    };
                    let rx_ptr = if expect_reply {
                        rx_buf.as_mut_ptr().cast::<c_void>()
                    } else {
                        ptr::null_mut()
                    };
                    let mut rx_len: usize = 0;
                    let ret = unsafe {
                        libnspire_sys::nspire_raw_service(
                            h,
                            sid,
                            tx_ptr,
                            payload.len(),
                            rx_ptr,
                            rx_buf.len(),
                            &mut rx_len,
                        )
                    };
                    check(ret, &format!("raw_service(0x{sid:04x})"))?;
                    rx_buf.truncate(rx_len);
                    Ok(rx_buf)
                });
                let _ = reply.send(res);
            }
        }
    }
}
