//! Protocole IPC local binaire (127.0.0.1:4061) entre le demon unifie
//! `nspire-win.exe` (qui monte `N:\` et garde l'unique handle USB ouvert)
//! et les clients de controle (`nspire-ctl.exe`, scripts, agents).

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::{NspireDeviceInfo, NspireEntry, NspireEntryType};

pub const DEFAULT_RPC_ADDR: &str = "127.0.0.1:4061";

#[derive(Clone, Debug)]
pub enum RpcRequest {
    Status,
    Ping { payload: Vec<u8> },
    Screenshot,
    SendKeys { steps: Vec<(u32, u64)> }, // (keycode, delay_after_ms)
    ListDir { path: String },
    ReadFile { path: String },
    WriteFile { path: String, data: Vec<u8> },
    DeleteEntry { path: String },
    CreateDir { path: String },
    MoveEntry { src: String, dst: String, replace: bool },
    RawService { sid: u16, payload: Vec<u8>, expect_reply: bool },
    InvalidateCache,
}

#[derive(Clone, Debug)]
pub enum RpcResponse {
    OkEmpty,
    Status(NspireDeviceInfo),
    Pong { payload: Vec<u8>, rtt_us: u64 },
    Screenshot { width: u16, height: u16, png: Vec<u8> },
    DirEntries(Vec<NspireEntry>),
    Bytes(Vec<u8>),
    Error(String),
}

fn put_u8(b: &mut Vec<u8>, v: u8) { b.push(v); }
fn put_u16(b: &mut Vec<u8>, v: u16) { b.extend_from_slice(&v.to_le_bytes()); }
fn put_u32(b: &mut Vec<u8>, v: u32) { b.extend_from_slice(&v.to_le_bytes()); }
fn put_u64(b: &mut Vec<u8>, v: u64) { b.extend_from_slice(&v.to_le_bytes()); }
fn put_bytes(b: &mut Vec<u8>, s: &[u8]) {
    put_u32(b, s.len() as u32);
    b.extend_from_slice(s);
}
fn put_str(b: &mut Vec<u8>, s: &str) { put_bytes(b, s.as_bytes()); }

struct Cursor<'a> { buf: &'a [u8], pos: usize }
impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self { Self { buf, pos: 0 } }
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.pos + n > self.buf.len() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "frame tronquee"));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> io::Result<u8> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> io::Result<u16> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap())) }
    fn u32(&mut self) -> io::Result<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> io::Result<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn string(&mut self) -> io::Result<String> {
        let v = self.bytes()?;
        String::from_utf8(v).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

impl RpcRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::new();
        match self {
            Self::Status => put_u8(&mut b, 1),
            Self::Ping { payload } => { put_u8(&mut b, 2); put_bytes(&mut b, payload); }
            Self::Screenshot => put_u8(&mut b, 3),
            Self::SendKeys { steps } => {
                put_u8(&mut b, 4);
                put_u32(&mut b, steps.len() as u32);
                for &(code, delay) in steps {
                    put_u32(&mut b, code);
                    put_u64(&mut b, delay);
                }
            }
            Self::ListDir { path } => { put_u8(&mut b, 5); put_str(&mut b, path); }
            Self::ReadFile { path } => { put_u8(&mut b, 6); put_str(&mut b, path); }
            Self::WriteFile { path, data } => {
                put_u8(&mut b, 7);
                put_str(&mut b, path);
                put_bytes(&mut b, data);
            }
            Self::DeleteEntry { path } => { put_u8(&mut b, 8); put_str(&mut b, path); }
            Self::CreateDir { path } => { put_u8(&mut b, 9); put_str(&mut b, path); }
            Self::MoveEntry { src, dst, replace } => {
                put_u8(&mut b, 10);
                put_str(&mut b, src);
                put_str(&mut b, dst);
                put_u8(&mut b, u8::from(*replace));
            }
            Self::RawService { sid, payload, expect_reply } => {
                put_u8(&mut b, 11);
                put_u16(&mut b, *sid);
                put_bytes(&mut b, payload);
                put_u8(&mut b, u8::from(*expect_reply));
            }
            Self::InvalidateCache => put_u8(&mut b, 12),
        }
        b
    }

    pub fn decode(buf: &[u8]) -> io::Result<Self> {
        let mut c = Cursor::new(buf);
        Ok(match c.u8()? {
            1 => Self::Status,
            2 => Self::Ping { payload: c.bytes()? },
            3 => Self::Screenshot,
            4 => {
                let n = c.u32()? as usize;
                let mut steps = Vec::with_capacity(n);
                for _ in 0..n {
                    steps.push((c.u32()?, c.u64()?));
                }
                Self::SendKeys { steps }
            }
            5 => Self::ListDir { path: c.string()? },
            6 => Self::ReadFile { path: c.string()? },
            7 => Self::WriteFile { path: c.string()?, data: c.bytes()? },
            8 => Self::DeleteEntry { path: c.string()? },
            9 => Self::CreateDir { path: c.string()? },
            10 => Self::MoveEntry { src: c.string()?, dst: c.string()?, replace: c.u8()? != 0 },
            11 => Self::RawService { sid: c.u16()?, payload: c.bytes()?, expect_reply: c.u8()? != 0 },
            12 => Self::InvalidateCache,
            op => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("op inconnu {op}"))),
        })
    }
}

impl RpcResponse {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::new();
        match self {
            Self::OkEmpty => put_u8(&mut b, 0),
            Self::Status(i) => {
                put_u8(&mut b, 1);
                put_u64(&mut b, i.storage_free);
                put_u64(&mut b, i.storage_total);
                put_u64(&mut b, i.ram_free);
                put_u64(&mut b, i.ram_total);
                put_str(&mut b, &i.os_version);
                put_str(&mut b, &i.boot1_version);
                put_str(&mut b, &i.boot2_version);
                put_str(&mut b, &i.device_name);
                put_str(&mut b, &i.electronic_id);
                put_u32(&mut b, i.hw_type);
                put_u8(&mut b, i.clock_speed);
                put_u32(&mut b, i.battery_status);
                put_u8(&mut b, u8::from(i.is_charging));
                put_u16(&mut b, i.lcd_width);
                put_u16(&mut b, i.lcd_height);
                put_u8(&mut b, i.lcd_bpp);
                put_u32(&mut b, i.runlevel);
            }
            Self::Pong { payload, rtt_us } => {
                put_u8(&mut b, 2);
                put_bytes(&mut b, payload);
                put_u64(&mut b, *rtt_us);
            }
            Self::Screenshot { width, height, png } => {
                put_u8(&mut b, 3);
                put_u16(&mut b, *width);
                put_u16(&mut b, *height);
                put_bytes(&mut b, png);
            }
            Self::DirEntries(list) => {
                put_u8(&mut b, 4);
                put_u32(&mut b, list.len() as u32);
                for e in list {
                    put_str(&mut b, &e.name);
                    put_u8(&mut b, u8::from(e.entry_type == NspireEntryType::Directory));
                    put_u64(&mut b, e.size);
                    put_u64(&mut b, e.date);
                }
            }
            Self::Bytes(data) => {
                put_u8(&mut b, 5);
                put_bytes(&mut b, data);
            }
            Self::Error(msg) => {
                put_u8(&mut b, 255);
                put_str(&mut b, msg);
            }
        }
        b
    }

    pub fn decode(buf: &[u8]) -> io::Result<Self> {
        let mut c = Cursor::new(buf);
        Ok(match c.u8()? {
            0 => Self::OkEmpty,
            1 => Self::Status(NspireDeviceInfo {
                storage_free: c.u64()?,
                storage_total: c.u64()?,
                ram_free: c.u64()?,
                ram_total: c.u64()?,
                os_version: c.string()?,
                boot1_version: c.string()?,
                boot2_version: c.string()?,
                device_name: c.string()?,
                electronic_id: c.string()?,
                hw_type: c.u32()?,
                clock_speed: c.u8()?,
                battery_status: c.u32()?,
                is_charging: c.u8()? != 0,
                lcd_width: c.u16()?,
                lcd_height: c.u16()?,
                lcd_bpp: c.u8()?,
                runlevel: c.u32()?,
            }),
            2 => Self::Pong { payload: c.bytes()?, rtt_us: c.u64()? },
            3 => Self::Screenshot { width: c.u16()?, height: c.u16()?, png: c.bytes()? },
            4 => {
                let n = c.u32()? as usize;
                let mut out = Vec::with_capacity(n);
                for _ in 0..n {
                    let name = c.string()?;
                    let is_dir = c.u8()? != 0;
                    let size = c.u64()?;
                    let date = c.u64()?;
                    out.push(NspireEntry {
                        name,
                        entry_type: if is_dir { NspireEntryType::Directory } else { NspireEntryType::File },
                        size,
                        date,
                    });
                }
                Self::DirEntries(out)
            }
            5 => Self::Bytes(c.bytes()?),
            255 => Self::Error(c.string()?),
            op => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("resp inconnue {op}"))),
        })
    }
}

pub fn write_frame(stream: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
    stream.write_all(&(payload.len() as u32).to_le_bytes())?;
    stream.write_all(payload)?;
    stream.flush()
}

pub fn read_frame(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > 64 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame > 64 Mo"));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

pub fn rpc_call(addr: impl ToSocketAddrs, req: &RpcRequest, timeout: Duration) -> io::Result<RpcResponse> {
    let addr = addr.to_socket_addrs()?.next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "adresse RPC invalide"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    write_frame(&mut stream, &req.encode())?;
    let resp_bytes = read_frame(&mut stream)?;
    RpcResponse::decode(&resp_bytes)
}
