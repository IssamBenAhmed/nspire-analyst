use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use nspire_transport::keys::{char_to_keycode, is_ti_home_screen, lookup_key};
use nspire_transport::rpc::{rpc_call, RpcRequest, RpcResponse, DEFAULT_RPC_ADDR};
use nspire_transport::{NspireClient, NspireDeviceInfo, NspireEntry, NspireEntryType, TransportConfig};
use serde_json::{json, Value};

enum Backend {
    Daemon(String),
    Direct(NspireClient),
}

impl Backend {
    fn connect() -> Self {
        let addr = env::var("NSPIRE_RPC_ADDR").unwrap_or_else(|_| DEFAULT_RPC_ADDR.to_string());
        // Sonde rapide du demon nspire-win.exe (qui monte N:\ en meme temps)
        if std::net::TcpStream::connect_timeout(
            &addr.parse().expect("RPC addr"),
            Duration::from_millis(250),
        )
        .is_ok()
        {
            return Self::Daemon(addr);
        }
        let cfg = TransportConfig::default();
        let client = NspireClient::start(cfg);
        for _ in 0..2 {
            if client.ping().is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        Self::Direct(client)
    }

    fn mode_label(&self) -> &'static str {
        match self {
            Self::Daemon(_) => "UNIFIED_DAEMON (partage temps reel avec N:\\)",
            Self::Direct(_) => "DIRECT_USB (sans N:\\)",
        }
    }

    fn status(&self) -> Result<NspireDeviceInfo, String> {
        match self {
            Self::Daemon(addr) => match rpc_call(addr.as_str(), &RpcRequest::Status, Duration::from_secs(60))
                .map_err(|e| e.to_string())?
            {
                RpcResponse::Status(i) => Ok(i),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.device_info().map_err(|e| e.to_string()),
        }
    }

    fn ping(&self, payload: Vec<u8>) -> Result<(Vec<u8>, u64), String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::Ping { payload },
                Duration::from_secs(30),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::Pong { payload, rtt_us } => Ok((payload, rtt_us)),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.echo_ping(payload).map_err(|e| e.to_string()),
        }
    }

    fn screenshot(&self) -> Result<(u16, u16, Vec<u8>), String> {
        match self {
            Self::Daemon(addr) => {
                match rpc_call(addr.as_str(), &RpcRequest::Screenshot, Duration::from_secs(60))
                    .map_err(|e| e.to_string())?
                {
                    RpcResponse::Screenshot { width, height, png } => Ok((width, height, png)),
                    RpcResponse::Error(e) => Err(e),
                    other => Err(format!("reponse inattendue: {other:?}")),
                }
            }
            Self::Direct(c) => c.screenshot_png().map_err(|e| e.to_string()),
        }
    }

    fn send_keys(&self, steps: Vec<(u32, u64)>) -> Result<(), String> {
        let extra_ms: u64 = steps.iter().map(|(_, d)| *d).sum();
        let timeout = Duration::from_secs(60) + Duration::from_millis(extra_ms + 5000);
        match self {
            Self::Daemon(addr) => {
                match rpc_call(addr.as_str(), &RpcRequest::SendKeys { steps }, timeout)
                    .map_err(|e| e.to_string())?
                {
                    RpcResponse::OkEmpty => Ok(()),
                    RpcResponse::Error(e) => Err(e),
                    other => Err(format!("reponse inattendue: {other:?}")),
                }
            }
            Self::Direct(c) => c.send_keys(steps).map_err(|e| e.to_string()),
        }
    }

    fn list_dir(&self, path: &str) -> Result<Vec<NspireEntry>, String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::ListDir {
                    path: path.to_string(),
                },
                Duration::from_secs(60),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::DirEntries(e) => Ok(e),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.list_dir(path).map_err(|e| e.to_string()),
        }
    }

    fn read_file(&self, path: &str) -> Result<Vec<u8>, String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::ReadFile {
                    path: path.to_string(),
                },
                Duration::from_secs(310),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::Bytes(b) => Ok(b),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.read_file(path).map_err(|e| e.to_string()),
        }
    }

    fn write_file(&self, path: &str, data: Vec<u8>) -> Result<(), String> {
        let timeout = Duration::from_secs(70 + (data.len() as u64) / 40_000);
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::WriteFile {
                    path: path.to_string(),
                    data,
                },
                timeout,
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::OkEmpty => Ok(()),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.write_file(path, data).map_err(|e| e.to_string()),
        }
    }

    fn delete_entry(&self, path: &str) -> Result<(), String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::DeleteEntry {
                    path: path.to_string(),
                },
                Duration::from_secs(60),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::OkEmpty => Ok(()),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.delete_file(path).map_err(|e| e.to_string()),
        }
    }

    fn create_dir(&self, path: &str) -> Result<(), String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::CreateDir {
                    path: path.to_string(),
                },
                Duration::from_secs(60),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::OkEmpty => Ok(()),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.create_dir(path).map_err(|e| e.to_string()),
        }
    }

    fn move_entry(&self, src: &str, dst: &str) -> Result<(), String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::MoveEntry {
                    src: src.to_string(),
                    dst: dst.to_string(),
                    replace: true,
                },
                Duration::from_secs(60),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::OkEmpty => Ok(()),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c.move_entry(src, dst).map_err(|e| e.to_string()),
        }
    }

    fn raw_service(&self, sid: u16, payload: Vec<u8>, expect_reply: bool) -> Result<Vec<u8>, String> {
        match self {
            Self::Daemon(addr) => match rpc_call(
                addr.as_str(),
                &RpcRequest::RawService {
                    sid,
                    payload,
                    expect_reply,
                },
                Duration::from_secs(60),
            )
            .map_err(|e| e.to_string())?
            {
                RpcResponse::Bytes(b) => Ok(b),
                RpcResponse::Error(e) => Err(e),
                other => Err(format!("reponse inattendue: {other:?}")),
            },
            Self::Direct(c) => c
                .raw_service(sid, payload, expect_reply)
                .map_err(|e| e.to_string()),
        }
    }
}

fn parse_key_sequence(tokens: &[String], default_delay_ms: u64) -> Result<Vec<(u32, u64)>, String> {
    let mut steps: Vec<(u32, u64)> = Vec::new();
    for tok in tokens {
        let up = tok.trim().to_ascii_uppercase();
        if let Some(ms_str) = up.strip_prefix("WAIT:").or_else(|| up.strip_prefix("SLEEP:")) {
            let ms: u64 = ms_str
                .parse()
                .map_err(|_| format!("delai invalide dans '{tok}'"))?;
            if let Some(last) = steps.last_mut() {
                last.1 += ms;
            } else {
                thread::sleep(Duration::from_millis(ms));
            }
            continue;
        }
        let code = lookup_key(tok).ok_or_else(|| format!("touche inconnue: '{tok}'"))?;
        steps.push((code, default_delay_ms));
    }
    Ok(steps)
}

fn text_to_steps(text: &str, delay_ms: u64, press_enter: bool) -> Result<Vec<(u32, u64)>, String> {
    let mut steps = Vec::new();
    for ch in text.chars() {
        let code = char_to_keycode(ch)
            .ok_or_else(|| format!("caractere non supporte par le clavier TI-Nspire: '{ch}'"))?;
        steps.push((code, delay_ms));
    }
    if press_enter {
        steps.push((0x0D1000, delay_ms));
    }
    Ok(steps)
}

/// Convertit une expression mathematique ASCII en frappes TI-Nspire 2D MathPrint :
/// dans l'editeur 2D TI-OS, `^` place le curseur dans la boite d'exposant et il faut
/// envoyer `RIGHT` a la fin de l'exposant (ex. `x^4-1` ou `2^(n+1)+3`) pour redescendre
/// sur la ligne de base avant les operateurs suivants.
fn math_expr_to_steps(expr: &str, delay_ms: u64, press_enter: bool) -> Result<Vec<(u32, u64)>, String> {
    let chars: Vec<char> = expr.chars().collect();
    let right = lookup_key("RIGHT").unwrap();
    let mut steps = Vec::new();
    let mut i = 0usize;
    let mut exp_paren_return_depths: Vec<usize> = Vec::new();
    let mut paren_depth = 0usize;
    let mut in_bare_exp = false;
    let mut bare_exp_started = false;

    while i < chars.len() {
        let ch = chars[i];

        if in_bare_exp {
            let is_exp_atom = ch.is_ascii_alphanumeric()
                || ch == '_'
                || ch == '.'
                || (!bare_exp_started && (ch == '-' || ch == '+'));
            if is_exp_atom {
                bare_exp_started = true;
            } else {
                steps.push((right, delay_ms));
                in_bare_exp = false;
                bare_exp_started = false;
            }
        }

        let code = char_to_keycode(ch)
            .ok_or_else(|| format!("caractere non supporte par le clavier TI-Nspire: '{ch}'"))?;
        steps.push((code, delay_ms));

        if ch == '^' {
            if chars.get(i + 1) == Some(&'(') {
                exp_paren_return_depths.push(paren_depth);
            } else {
                in_bare_exp = true;
                bare_exp_started = false;
            }
        } else if ch == '(' {
            paren_depth += 1;
        } else if ch == ')' {
            paren_depth = paren_depth.saturating_sub(1);
            if exp_paren_return_depths.last() == Some(&paren_depth) {
                exp_paren_return_depths.pop();
                if i + 1 < chars.len() {
                    steps.push((right, delay_ms));
                }
            }
        }

        i += 1;
    }

    if press_enter {
        steps.push((0x0D1000, delay_ms));
    }
    Ok(steps)
}

fn format_status(b: &Backend, i: &NspireDeviceInfo) -> String {
    let ram_used = i.ram_total.saturating_sub(i.ram_free);
    let stor_used = i.storage_total.saturating_sub(i.storage_free);
    let batt_label = match i.battery_status {
        0x00 => "Powered/Full (0x00)".to_string(),
        0x7F => "OK (0x7F)".to_string(),
        0xF1 => "LOW (0xF1)".to_string(),
        other => format!("USB/Ext (0x{other:02X})"),
    };
    format!(
        "=== TI-Nspire System & Memory Telemetry ===\n\
         Transport     : {}\n\
         Device        : {} (ID: {})\n\
         Firmware      : OS {} | Boot1 {} | Boot2 {} | RunLevel {}\n\
         Hardware      : hw_type=0x{:02x} | clock_speed_reg={} | LCD={}x{} ({} bpp)\n\
         Power         : Battery={} | Charging={}\n\
         RAM (SDRAM)   : {:.2} MB free / {:.2} MB total ({:.2} MB used | {} / {} B)\n\
         Flash (NAND)  : {:.2} MB free / {:.2} MB total ({:.2} MB used | {} / {} B)",
        b.mode_label(),
        i.device_name,
        i.electronic_id,
        i.os_version,
        i.boot1_version,
        i.boot2_version,
        i.runlevel,
        i.hw_type,
        i.clock_speed,
        i.lcd_width,
        i.lcd_height,
        i.lcd_bpp,
        batt_label,
        i.is_charging,
        i.ram_free as f64 / 1048576.0,
        i.ram_total as f64 / 1048576.0,
        ram_used as f64 / 1048576.0,
        i.ram_free,
        i.ram_total,
        i.storage_free as f64 / 1048576.0,
        i.storage_total as f64 / 1048576.0,
        stor_used as f64 / 1048576.0,
        i.storage_free,
        i.storage_total
    )
}

fn print_status(b: &Backend, i: &NspireDeviceInfo) {
    println!("{}", format_status(b, i));
}

fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != ':').collect();
    let clean = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")).unwrap_or(&clean);
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 2 != 0 {
        return Err("chaine hex de longueur impaire".to_string());
    }
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

/// Place TI-OS sur l'ecran d'Accueil de facon fermee (verification visuelle PNG)
/// afin d'eviter l'effet bascule de la touche HOME lorsqu'on est deja sur l'Accueil.
fn ensure_ti_home(b: &Backend) -> Result<(), String> {
    if let Ok((_, _, png)) = b.screenshot() {
        if is_ti_home_screen(&png) {
            return Ok(());
        }
    }
    let esc = lookup_key("ESC").unwrap();
    let home = lookup_key("HOME").unwrap();
    // 750 ms : couvre l'animation horizontale complete de retour a l'Accueil TI-OS 6.4
    b.send_keys(vec![(esc, 100), (esc, 100), (home, 750)])?;
    if let Ok((_, _, png)) = b.screenshot() {
        if !is_ti_home_screen(&png) {
            b.send_keys(vec![(home, 750)])?;
        }
    }
    Ok(())
}

/// Lance une cible TI-OS ou un binaire .tns dans Mes Classeurs par navigation
/// deterministe au clavier USB (0x4042) avec verification visuelle de l'Accueil.
fn launch_tns_by_path(b: &Backend, target_path: &str) -> Result<(), String> {
    let clean = target_path.trim().trim_start_matches("/documents");
    let parts: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return Err("chemin cible vide".to_string());
    }

    let disp_key = |s: &str| -> String {
        let low = s.to_ascii_lowercase();
        low.strip_suffix(".tns").unwrap_or(&low).to_string()
    };

    // Pre-calculer l'index exact (0-based) de chaque segment dans l'ordre
    // d'affichage TI-OS (dossiers tries A-Z, puis fichiers sans '.tns' tries A-Z).
    let mut nav_indices: Vec<(usize, bool)> = Vec::new();
    let mut cur_dir = String::from("/");
    for (idx, seg) in parts.iter().enumerate() {
        let mut entries = b.list_dir(&cur_dir)?;
        entries.retain(|e| !e.name.eq_ignore_ascii_case("NspireLogs.zip"));
        entries.sort_by(|a, c| {
            let a_dir = a.entry_type == NspireEntryType::Directory;
            let c_dir = c.entry_type == NspireEntryType::Directory;
            c_dir
                .cmp(&a_dir)
                .then_with(|| disp_key(&a.name).cmp(&disp_key(&c.name)))
        });
        let seg_key = disp_key(seg);
        let pos = entries
            .iter()
            .position(|e| e.name.eq_ignore_ascii_case(seg) || disp_key(&e.name) == seg_key)
            .ok_or_else(|| format!("introuvable dans '{cur_dir}': '{seg}'"))?;
        let is_dir = entries[pos].entry_type == NspireEntryType::Directory;
        nav_indices.push((pos, is_dir || idx + 1 < parts.len()));
        if cur_dir == "/" {
            cur_dir = format!("/{}", entries[pos].name);
        } else {
            cur_dir = format!("{cur_dir}/{}", entries[pos].name);
        }
    }

    // 1. Rejoindre l'Accueil TI-OS de facon certaine (verification visuelle)
    ensure_ti_home(b)?;

    // 2. Ouvrir "2 Parcourir" (attendre la fin de l'animation de glissement ~700 ms)
    let two = lookup_key("2").unwrap();
    let left = lookup_key("LEFT").unwrap();
    let right = lookup_key("RIGHT").unwrap();
    let up = lookup_key("UP").unwrap();
    let down = lookup_key("DOWN").unwrap();
    let enter = lookup_key("ENTER").unwrap();

    let mut steps: Vec<(u32, u64)> = Vec::new();
    steps.push((two, 720));

    // Replier le noeud racine "Mes classeurs" puis le re-deployer positionne sur son 1er enfant :
    // LEFT x6 remonte depuis n'importe quelle profondeur jusqu'a "Mes classeurs" et le replie,
    // UP x4 garantit la ligne 0 ("Mes classeurs"), puis ENTER re-deploie "Mes classeurs"
    // et place automatiquement le curseur bleu sur l'entree racine index 0 (ex: Apps) !
    for _ in 0..6 {
        steps.push((left, 65));
    }
    for _ in 0..4 {
        steps.push((up, 55));
    }
    let _ = right;
    steps.push((enter, 220));

    // Sur TI-OS 6.4, ENTER sur un dossier replie le deploie ET place deja la
    // selection sur son enfant index 0 : aucun DOWN supplementaire avant 0..pos.
    for &(pos, is_dir) in &nav_indices {
        for _ in 0..pos {
            steps.push((down, 85));
        }
        steps.push((enter, if is_dir { 240 } else { 150 }));
    }

    b.send_keys(steps)
}

fn backup_dir(b: &Backend, calc_dir: &str, local_dir: &Path, count: &mut usize, bytes: &mut u64) {
    fs::create_dir_all(local_dir).expect("mkdir local");
    let entries = match b.list_dir(calc_dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[ERR] list_dir({calc_dir}): {e}");
            return;
        }
    };
    for e in entries {
        if e.name.eq_ignore_ascii_case("NspireLogs.zip") {
            continue;
        }
        let calc_path = if calc_dir == "/" {
            format!("/{}", e.name)
        } else {
            format!("{calc_dir}/{}", e.name)
        };
        let local_path = local_dir.join(&e.name);
        match e.entry_type {
            NspireEntryType::Directory => backup_dir(b, &calc_path, &local_path, count, bytes),
            NspireEntryType::File => {
                if let Ok(meta) = fs::metadata(&local_path) {
                    if meta.len() == e.size {
                        *count += 1;
                        *bytes += e.size;
                        continue;
                    }
                }
                match b.read_file(&calc_path) {
                    Ok(data) => {
                        fs::write(&local_path, &data).expect("write local");
                        *count += 1;
                        *bytes += data.len() as u64;
                        println!("[OK] {calc_path} ({} B)", data.len());
                    }
                    Err(err) => eprintln!("[ERR] read_file({calc_path}): {err}"),
                }
            }
        }
    }
}

fn run_cmd(b: &Backend, args: &[String]) -> Result<(), String> {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("status");
    match cmd {
        "status" | "info" | "mem" => {
            let info = b.status()?;
            print_status(b, &info);
        }
        "ping" => {
            let payload = args
                .get(1)
                .map(|s| s.as_bytes().to_vec())
                .unwrap_or_else(|| b"NSPIRE_ECHO_OK".to_vec());
            let (rx, rtt_us) = b.ping(payload)?;
            println!(
                "PONG ({} bytes, {:.2} ms) via {}: {}",
                rx.len(),
                rtt_us as f64 / 1000.0,
                b.mode_label(),
                String::from_utf8_lossy(&rx)
            );
        }
        "screen" | "screenshot" => {
            let out = args.get(1).map(|s| s.as_str()).unwrap_or("screen.png");
            let t0 = Instant::now();
            let (w, h, png) = b.screenshot()?;
            if let Some(par) = Path::new(out).parent() {
                if !par.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(par);
                }
            }
            fs::write(out, &png).map_err(|e| e.to_string())?;
            println!(
                "SCREENSHOT {}x{} -> {} ({} B) in {:.2}s",
                w,
                h,
                out,
                png.len(),
                t0.elapsed().as_secs_f64()
            );
        }
        "key" | "keys" | "press" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl key <KEY1> [KEY2 | WAIT:300 ...]".to_string());
            }
            let steps = parse_key_sequence(&args[1..], 90)?;
            let count = steps.len();
            b.send_keys(steps)?;
            println!("SENT {count} key event(s)");
        }
        "type" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl type \"<texte>\" [--enter]".to_string());
            }
            let enter = args.iter().any(|a| a == "--enter" || a == "-e");
            let steps = text_to_steps(&args[1], 55, enter)?;
            let count = steps.len();
            b.send_keys(steps)?;
            println!("TYPED {count} character event(s)");
        }
        "eval" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl eval \"<expression>\" [screenshot.png]".to_string());
            }
            ensure_ti_home(b)?;
            let mut steps = vec![
                (lookup_key("A").unwrap(), 720),
                (lookup_key("CLEAR").unwrap(), 80),
            ];
            steps.extend(math_expr_to_steps(&args[1], 55, true)?);
            b.send_keys(steps)?;
            thread::sleep(Duration::from_millis(350));
            if let Some(out) = args.get(2) {
                if let Some(par) = Path::new(out).parent() {
                    if !par.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(par);
                    }
                }
                let (w, h, png) = b.screenshot()?;
                fs::write(out, &png).map_err(|e| e.to_string())?;
                println!("EVAL + SCREENSHOT {}x{} -> {}", w, h, out);
            } else {
                println!("EVAL_SENT: {}", args[1]);
            }
        }
        "apps" => {
            println!("{}", format_apps_catalog(b)?);
        }
        "launch" | "open" => {
            let target = args.get(1).map(|s| s.as_str()).unwrap_or("nlauncher");
            launch_target(b, target)?;
            println!("LAUNCHED {target}");
        }
        "ls" | "dir" => {
            let p = args.get(1).map(|s| s.as_str()).unwrap_or("/");
            let entries = b.list_dir(p)?;
            for e in entries {
                let t = if e.entry_type == NspireEntryType::Directory {
                    "DIR "
                } else {
                    "FILE"
                };
                println!("{t} {:>10} B  {}", e.size, e.name);
            }
        }
        "cat" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl cat <remote_file>".to_string());
            }
            let data = b.read_file(&args[1])?;
            print!("{}", String::from_utf8_lossy(&data));
        }
        "pull" => {
            if args.len() < 3 {
                return Err("Usage: nspire-ctl pull <remote> <local>".to_string());
            }
            let data = b.read_file(&args[1])?;
            if let Some(par) = Path::new(&args[2]).parent() {
                if !par.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(par);
                }
            }
            fs::write(&args[2], &data).map_err(|e| e.to_string())?;
            println!("PULLED {} -> {} ({} B)", args[1], args[2], data.len());
        }
        "push" => {
            if args.len() < 3 {
                return Err("Usage: nspire-ctl push <local> <remote>".to_string());
            }
            let data = fs::read(&args[1]).map_err(|e| e.to_string())?;
            let len = data.len();
            b.write_file(&args[2], data)?;
            println!("PUSHED {} -> {} ({} B)", args[1], args[2], len);
        }
        "rm" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl rm <remote...>".to_string());
            }
            for target in &args[1..] {
                match b.delete_entry(target) {
                    Ok(()) => println!("DELETED {target}"),
                    Err(e) => eprintln!("ERR({target}): {e}"),
                }
            }
        }
        "mkdir" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl mkdir <remote>".to_string());
            }
            b.create_dir(&args[1])?;
            println!("MKDIR {}", args[1]);
        }
        "mv" => {
            if args.len() < 3 {
                return Err("Usage: nspire-ctl mv <src> <dst>".to_string());
            }
            b.move_entry(&args[1], &args[2])?;
            println!("MOVED {} -> {}", args[1], args[2]);
        }
        "raw" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl raw <sid_hex> [payload_hex] [--no-reply]".to_string());
            }
            let sid_str = args[1].trim_start_matches("0x").trim_start_matches("0X");
            let sid = u16::from_str_radix(sid_str, 16).map_err(|e| e.to_string())?;
            let expect_reply = !args.iter().any(|a| a == "--no-reply");
            let payload = match args.get(2) {
                Some(h) if h != "--no-reply" => parse_hex(h)?,
                _ => Vec::new(),
            };
            let rx = b.raw_service(sid, payload, expect_reply)?;
            let hex: Vec<String> = rx.iter().map(|byte| format!("{byte:02x}")).collect();
            println!("RAW 0x{sid:04x} ({} B): {}", rx.len(), hex.join(" "));
        }
        "backup" => {
            if args.len() < 2 {
                return Err("Usage: nspire-ctl backup <local_dir>".to_string());
            }
            let dst = Path::new(&args[1]);
            let t0 = Instant::now();
            let mut count = 0usize;
            let mut bytes = 0u64;
            backup_dir(b, "/", dst, &mut count, &mut bytes);
            println!(
                "BACKUP DONE: {count} files, {bytes} bytes ({:.2} MB) in {:.2}s",
                bytes as f64 / 1048576.0,
                t0.elapsed().as_secs_f64()
            );
        }
        "shell" => {
            println!("=== Nspire Unified Interactive Shell ({}) ===", b.mode_label());
            println!("Commandes: status, apps, ping, screen <png>, key <K...>, type <txt>, eval <expr> [png], launch <app>, ls [dir], cat <f>, pull, push, rm, mkdir, mv, raw, exit");
            let stdin = io::stdin();
            loop {
                print!("nspire> ");
                let _ = io::stdout().flush();
                let mut line = String::new();
                if stdin.lock().read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                    break;
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if matches!(trimmed, "exit" | "quit") {
                    break;
                }
                let parts = split_shell_words(trimmed);
                if let Err(e) = run_cmd(b, &parts) {
                    eprintln!("ERR: {e}");
                }
            }
        }
        _ => {
            return Err(help_text());
        }
    }
    Ok(())
}

fn launch_target(b: &Backend, target: &str) -> Result<(), String> {
    match target.to_ascii_lowercase().as_str() {
        "home" => ensure_ti_home(b),
        "calc" | "scratchpad" => {
            ensure_ti_home(b)?;
            b.send_keys(vec![(lookup_key("A").unwrap(), 720)])
        }
        "graph" | "graphs" => {
            ensure_ti_home(b)?;
            b.send_keys(vec![(lookup_key("B").unwrap(), 720)])
        }
        "docs" | "files" => {
            ensure_ti_home(b)?;
            b.send_keys(vec![(lookup_key("2").unwrap(), 720)])
        }
        "nlauncher" | "n-launcher" => launch_tns_by_path(b, "/Apps/N-Launcher.tns"),
        "khicas" => launch_tns_by_path(b, "/Apps/KhiCAS/khicas.tns"),
        "minecraft" | "crafti" => launch_tns_by_path(b, "/Apps/crafti.tns"),
        "npdf" | "pdf" => launch_tns_by_path(b, "/Apps/nPDF.tns"),
        "mviewer" | "image" => launch_tns_by_path(b, "/Apps/mviewer_cx.tns"),
        "nide" | "code" => launch_tns_by_path(b, "/Apps/nIDE.v4.0.tns"),
        "nspire_ai" | "ai" => launch_tns_by_path(b, "/Apps/nspire_ai.tns"),
        "luna" => launch_tns_by_path(b, "/Apps/luna.luax.tns"),
        other => launch_tns_by_path(b, other),
    }
}

fn format_apps_catalog(b: &Backend) -> Result<String, String> {
    let mut out = String::from("=== TI-Nspire Applications, Startup Hooks & Fiches ===\n");
    for dir in ["/Apps", "/Apps/KhiCAS", "/Fiches", "/ndless/startup"] {
        if let Ok(mut entries) = b.list_dir(dir) {
            entries.sort_by(|a, c| a.name.to_ascii_lowercase().cmp(&c.name.to_ascii_lowercase()));
            out.push_str(&format!("\n[{dir}]\n"));
            if entries.is_empty() {
                out.push_str("  (vide)\n");
            }
            for e in entries {
                if e.entry_type == NspireEntryType::File {
                    out.push_str(&format!("  - {:<24} ({:>7.1} KB)\n", e.name, e.size as f64 / 1024.0));
                }
            }
        }
    }
    out.push_str(
        "\nAlias rapides `nspire launch <alias>` : nlauncher, khicas, minecraft, npdf, mviewer, nide, nspire_ai, calc, graph, docs, home",
    );
    Ok(out)
}

fn help_text() -> String {
    String::from(
        "=== TI-Nspire Unified Controller & MCP Server (`nspire` / `nspire-ctl`) ===\n\
         Fonctionne EN MEME TEMPS que le lecteur USB Windows `N:\\` (via RPC 127.0.0.1:4061).\n\n\
         Commandes Systeme, Memoire & Ecran :\n\
         - nspire status | mem              : Telemetrie complete (OS, Boot1/2, LCD, SDRAM, NAND Flash)\n\
         - nspire ping [message]            : Test de latence Echo NavNet 0x4002\n\
         - nspire apps                      : Catalogue des applications (/Apps), hooks Ndless et /Fiches\n\
         - nspire screen [out.png]          : Capture d'ecran live 320x240 RGB 16-bpp (~0.2s)\n\n\
         Actions, Calcul CAS & Controle Clavier :\n\
         - nspire launch <cible>            : Lance nlauncher, khicas, minecraft, npdf, mviewer, nide, calc, docs, home ou /chemin.tns\n\
         - nspire eval \"<expr>\" [out.png]   : Ouvre le Scratchpad CAS, calcule l'expression en MathPrint 2D et capture le resultat\n\
         - nspire key <K1> [K2 | WAIT:300]  : Injection clavier directe (HOME, ENTER, ESC, UP/DOWN/LEFT/RIGHT, CLEAR, MENU...)\n\
         - nspire type \"<texte>\" [--enter]  : Frappe de texte ASCII directe\n\n\
         Fichiers (synchronises en temps reel avec le cache VFS de N:\\) :\n\
         - nspire ls [chemin]               : Liste un dossier de la calculatrice\n\
         - nspire cat <chemin.tns>          : Affiche un fichier texte/config distant\n\
         - nspire pull <calc> <pc>          : Telecharge un fichier depuis la calculatrice\n\
         - nspire push <pc> <calc>          : Envoie un fichier vers la calculatrice\n\
         - nspire rm <calc...>              : Supprime fichier(s) ou dossier(s)\n\
         - nspire mkdir <calc>              : Cree un dossier\n\
         - nspire mv <src> <dst>            : Deplace ou renomme une entree\n\
         - nspire backup <dossier_pc>       : Sauvegarde recursive integrale\n\n\
         Modes Avances :\n\
         - nspire raw <sid_hex> [data_hex]  : Echange brut sur un service NavNet (0x4001..0xFFFF)\n\
         - nspire shell                     : Shell interactif type SSH (`nspire> `)\n\
         - nspire mcp                       : Serveur MCP stdio JSON-RPC 2.0 (CLI / MCP clients)",
    )
}

fn mcp_tools_schema() -> Value {
    json!([
        {
            "name": "nspire_status",
            "description": "Retourne la telemetrie systeme et memoire en direct de la TI-Nspire CX II-T CAS (OS, Boot1, Boot2, LCD, SDRAM libre/totale, Flash NAND libre/totale, mode UNIFIED_DAEMON partage avec N:\\).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "nspire_ping",
            "description": "Mesure la latence USB temps reel via le service Echo NavNet 0x4002 sans interrompre N:\\.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "message": { "type": "string", "description": "Charge echo optionnelle (defaut: NSPIRE_ECHO_OK)" }
                }
            }
        },
        {
            "name": "nspire_apps",
            "description": "Liste le catalogue complet des applications installees (/Apps, /Apps/KhiCAS), des fiches (/Fiches) et des hooks de demarrage Ndless (/ndless/startup).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "nspire_screenshot",
            "description": "Capture l'ecran live 320x240 RGB 16-bpp de la calculatrice en PNG (~0.2s) en parallele de N:\\.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_path": { "type": "string", "description": "Chemin local du PNG a enregistrer (defaut: nspire_screen.png)" }
                }
            }
        },
        {
            "name": "nspire_launch",
            "description": "Lance immediatement une application ou un ecran sur la calculatrice (alias: nlauncher, khicas, minecraft, npdf, mviewer, nide, nspire_ai, calc, graph, docs, home, ou tout chemin /dossier/fichier.tns).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Alias d'application ou chemin .tns sur la calculatrice" }
                },
                "required": ["target"]
            }
        },
        {
            "name": "nspire_eval",
            "description": "Ouvre le Scratchpad CAS de la calculatrice, saisit une expression mathematique (avec gestion automatique des exposants 2D MathPrint ^) et l'evalue sur le moteur CAS materiel, avec capture d'ecran optionnelle du resultat.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "expression": { "type": "string", "description": "Expression CAS a evaluer, ex: factor(x^4-1) ou solve(x^2-5*x+6=0,x)" },
                    "screenshot_path": { "type": "string", "description": "Chemin PNG optionnel pour capturer le resultat affiche a l'ecran" }
                },
                "required": ["expression"]
            }
        },
        {
            "name": "nspire_send_keys",
            "description": "Injecte une sequence de touches sur le clavier de la calculatrice (ex: ['HOME', 'WAIT:300', '2', 'ENTER'] ou ['UP', 'DOWN', 'CLEAR', 'ESC']).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "keys": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Touches TI-Nspire ou pauses WAIT:<ms>"
                    }
                },
                "required": ["keys"]
            }
        },
        {
            "name": "nspire_type",
            "description": "Saisit une chaine de texte ASCII directement sur la calculatrice.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Texte ASCII a saisir" },
                    "press_enter": { "type": "boolean", "description": "Appuyer sur ENTER a la fin (defaut: false)" }
                },
                "required": ["text"]
            }
        },
        {
            "name": "nspire_ls",
            "description": "Liste le contenu d'un dossier sur la calculatrice (synchronise avec N:\\).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Chemin distant sur la calculatrice (defaut: /)" }
                }
            }
        },
        {
            "name": "nspire_read_file",
            "description": "Lit un fichier depuis la calculatrice (l'enregistre sur le PC si local_path est fourni, sinon retourne son apercu UTF-8/taille).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote_path": { "type": "string", "description": "Chemin du fichier sur la calculatrice (ex: /ndless/nlauncher.cfg.tns)" },
                    "local_path": { "type": "string", "description": "Chemin local optionnel ou sauvegarder le fichier" }
                },
                "required": ["remote_path"]
            }
        },
        {
            "name": "nspire_write_file",
            "description": "Ecrit un fichier .tns sur la calculatrice (depuis local_path ou depuis content UTF-8) et synchronise immediatement le cache VFS de N:\\.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote_path": { "type": "string", "description": "Chemin destination .tns sur la calculatrice" },
                    "local_path": { "type": "string", "description": "Chemin local du fichier source a envoyer" },
                    "content": { "type": "string", "description": "Contenu texte UTF-8 a ecrire si local_path n'est pas utilise" }
                },
                "required": ["remote_path"]
            }
        },
        {
            "name": "nspire_fs_op",
            "description": "Execute une operation systeme de fichiers sur la calculatrice (mkdir, delete, move) en synchronisant le cache VFS de N:\\.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["mkdir", "delete", "move"], "description": "Operation a effectuer" },
                    "path": { "type": "string", "description": "Chemin cible (ou source pour move)" },
                    "dest_path": { "type": "string", "description": "Chemin destination (requis pour move)" }
                },
                "required": ["action", "path"]
            }
        }
    ])
}

fn handle_mcp_tool_call(name: &str, args: &Value) -> Result<String, String> {
    let b = Backend::connect();
    match name {
        "nspire_status" => {
            let info = b.status()?;
            Ok(format_status(&b, &info))
        }
        "nspire_ping" => {
            let msg = args
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("NSPIRE_ECHO_OK");
            let (rx, us) = b.ping(msg.as_bytes().to_vec())?;
            Ok(format!(
                "PONG ({} bytes, {:.2} ms) via {}: {}",
                rx.len(),
                us as f64 / 1000.0,
                b.mode_label(),
                String::from_utf8_lossy(&rx)
            ))
        }
        "nspire_apps" => format_apps_catalog(&b),
        "nspire_screenshot" => {
            let out = args
                .get("output_path")
                .and_then(|v| v.as_str())
                .unwrap_or("nspire_screen.png");
            let t0 = Instant::now();
            let (w, h, png) = b.screenshot()?;
            if let Some(par) = Path::new(out).parent() {
                if !par.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(par);
                }
            }
            fs::write(out, &png).map_err(|e| e.to_string())?;
            Ok(format!(
                "SCREENSHOT {}x{} -> {} ({} B) in {:.2}s",
                w,
                h,
                out,
                png.len(),
                t0.elapsed().as_secs_f64()
            ))
        }
        "nspire_launch" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'target' requis")?;
            launch_target(&b, target)?;
            Ok(format!("LAUNCHED {target}"))
        }
        "nspire_eval" => {
            let expr = args
                .get("expression")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'expression' requis")?;
            ensure_ti_home(&b)?;
            let mut steps = vec![
                (lookup_key("A").unwrap(), 720),
                (lookup_key("CLEAR").unwrap(), 80),
            ];
            steps.extend(math_expr_to_steps(expr, 55, true)?);
            b.send_keys(steps)?;
            thread::sleep(Duration::from_millis(350));
            if let Some(out) = args.get("screenshot_path").and_then(|v| v.as_str()) {
                if !out.is_empty() {
                    if let Some(par) = Path::new(out).parent() {
                        if !par.as_os_str().is_empty() {
                            let _ = fs::create_dir_all(par);
                        }
                    }
                    let (w, h, png) = b.screenshot()?;
                    fs::write(out, &png).map_err(|e| e.to_string())?;
                    return Ok(format!("EVAL '{}' + SCREENSHOT {}x{} -> {}", expr, w, h, out));
                }
            }
            Ok(format!("EVAL_SENT: {expr}"))
        }
        "nspire_send_keys" => {
            let arr = args
                .get("keys")
                .and_then(|v| v.as_array())
                .ok_or("parametre 'keys' (tableau) requis")?;
            let tokens: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            let steps = parse_key_sequence(&tokens, 90)?;
            let count = steps.len();
            b.send_keys(steps)?;
            Ok(format!("SENT {count} key event(s)"))
        }
        "nspire_type" => {
            let text = args
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'text' requis")?;
            let enter = args
                .get("press_enter")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let steps = text_to_steps(text, 55, enter)?;
            let count = steps.len();
            b.send_keys(steps)?;
            Ok(format!("TYPED {count} character event(s)"))
        }
        "nspire_ls" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("/");
            let entries = b.list_dir(p)?;
            let mut out = format!("Listing de '{p}' ({} entrees):\n", entries.len());
            for e in entries {
                let kind = if e.entry_type == NspireEntryType::Directory {
                    "DIR "
                } else {
                    "FILE"
                };
                out.push_str(&format!("{kind} {:>10} B  {}\n", e.size, e.name));
            }
            Ok(out)
        }
        "nspire_read_file" => {
            let remote = args
                .get("remote_path")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'remote_path' requis")?;
            let data = b.read_file(remote)?;
            if let Some(local) = args.get("local_path").and_then(|v| v.as_str()) {
                if !local.is_empty() {
                    if let Some(par) = Path::new(local).parent() {
                        if !par.as_os_str().is_empty() {
                            let _ = fs::create_dir_all(par);
                        }
                    }
                    fs::write(local, &data).map_err(|e| e.to_string())?;
                    return Ok(format!("PULLED {remote} -> {local} ({} B)", data.len()));
                }
            }
            match std::str::from_utf8(&data) {
                Ok(txt) => Ok(format!("FILE {remote} ({} B UTF-8):\n{txt}", data.len())),
                Err(_) => Ok(format!("BINARY FILE {remote} ({} B)", data.len())),
            }
        }
        "nspire_write_file" => {
            let remote = args
                .get("remote_path")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'remote_path' requis")?;
            let data = if let Some(local) = args.get("local_path").and_then(|v| v.as_str()) {
                if !local.is_empty() {
                    fs::read(local).map_err(|e| e.to_string())?
                } else {
                    args.get("content")
                        .and_then(|v| v.as_str())
                        .ok_or("fournir 'local_path' ou 'content'")?
                        .as_bytes()
                        .to_vec()
                }
            } else {
                args.get("content")
                    .and_then(|v| v.as_str())
                    .ok_or("fournir 'local_path' ou 'content'")?
                    .as_bytes()
                    .to_vec()
            };
            let len = data.len();
            b.write_file(remote, data)?;
            Ok(format!("WROTE {remote} ({len} B)"))
        }
        "nspire_fs_op" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'action' requis")?;
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or("parametre 'path' requis")?;
            match action {
                "mkdir" => {
                    b.create_dir(path)?;
                    Ok(format!("MKDIR {path}"))
                }
                "delete" => {
                    b.delete_entry(path)?;
                    Ok(format!("DELETED {path}"))
                }
                "move" => {
                    let dst = args
                        .get("dest_path")
                        .and_then(|v| v.as_str())
                        .ok_or("parametre 'dest_path' requis pour move")?;
                    b.move_entry(path, dst)?;
                    Ok(format!("MOVED {path} -> {dst}"))
                }
                other => Err(format!("action inconnue: {other}")),
            }
        }
        other => Err(format!("outil MCP inconnu: {other}")),
    }
}

/// Lit un message JSON-RPC MCP sur stdin en acceptant AUSSI BIEN le format
/// JSON-par-ligne (MCP 2024-11-05+) que l'encapsulation `Content-Length: N`.
fn read_mcp_message(reader: &mut impl BufRead) -> io::Result<Option<(Value, bool)>> {
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim().trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') {
            let val: Value = serde_json::from_str(trimmed)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some((val, false)));
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            let len: usize = rest
                .trim()
                .parse()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            loop {
                let mut hdr = String::new();
                if reader.read_line(&mut hdr)? == 0 || hdr.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            let val: Value = serde_json::from_slice(&body)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some((val, true)));
        }
    }
}

fn write_mcp_message(out: &mut impl Write, val: &Value, use_content_length: bool) -> io::Result<()> {
    let serialized = serde_json::to_string(val)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if use_content_length {
        write!(out, "Content-Length: {}\r\n\r\n{}", serialized.len(), serialized)?;
    } else {
        writeln!(out, "{serialized}")?;
    }
    out.flush()
}

fn run_mcp_stdio() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Some((req, framed)) = read_mcp_message(&mut reader).map_err(|e| e.to_string())? {
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let id = req.get("id").cloned();

        // Notifications JSON-RPC (sans id) : aucune reponse attendue
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let id = id.unwrap();

        let reply = match method {
            "initialize" => {
                let client_ver = req
                    .pointer("/params/protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": client_ver,
                        "capabilities": { "tools": {} },
                        "serverInfo": {
                            "name": "nspire",
                            "version": "1.0.0"
                        }
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": mcp_tools_schema()
                }
            }),
            "tools/call" => {
                let tool_name = req
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let tool_args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match handle_mcp_tool_call(tool_name, &tool_args) {
                    Ok(text) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }]
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("Erreur Nspire MCP: {err}") }],
                            "isError": true
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Methode MCP non supportee: {method}")
                }
            }),
        };

        write_mcp_message(&mut writer, &reply, framed).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn split_shell_words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ' ' | '\t' if !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            other => cur.push(other),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Some(first) = args.first().map(|s| s.to_ascii_lowercase()) {
        if matches!(first.as_str(), "help" | "-h" | "--help") {
            println!("{}", help_text());
            return;
        }
        if matches!(first.as_str(), "mcp" | "--mcp") {
            if let Err(e) = run_mcp_stdio() {
                eprintln!("ERR MCP: {e}");
                std::process::exit(1);
            }
            return;
        }
    }
    let backend = Backend::connect();
    if let Err(e) = run_cmd(&backend, &args) {
        eprintln!("ERR: {e}");
        std::process::exit(1);
    }
}
