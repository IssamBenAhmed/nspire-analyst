# `nspire-drive` — Démon Unifié WinFsp `N:\`, Transport USB NNSE CX II, CLI & Serveur MCP

Ce workspace Rust + C/C++ constitue le cœur de production du projet TI-Nspire sous Windows 11. Il résout définitivement le problème d'exclusivité WinUSB en regroupant le système de fichiers virtuel **`N:\`** et le **contrôle système à distance (RPC + CLI + MCP)** au sein d'un **unique processus démon multi-threadé** (`nspire-win.exe`).

---

## 1. Architecture des Crates

### 1.1 `crates/libnspire-sys` (Couche C/C++ bas niveau & FFI)
Encapsule et étend `libnspire` pour le protocole **NNSE (NavNet SE)** spécifique aux **TI-Nspire CX II / CX II-T CAS** (`PID 0xE022`, trames jusqu'à `1440` octets) :
- **`c_src/cx2.cpp` & `c_src/cx2.h`** :
  - `assureReady()` : sonde rapide (`2 × 600 ms`) évitant l'attente de 50 s lorsqu'une session NNSE est déjà initialisée sur la calculatrice.
  - `packet_send_cx2()` : retransmission bornée avec bit `reqAck = 0x09` et mise en file différée (`deferStreamPacket`), en ignorant explicitement les notifications tardives de déconnexion `0x40DE` (`inner[8..9] == 0x40DE`).
  - `packet_recv_cx2()` : lecture bornée s'arrêtant après **2 timeouts consécutifs** (`2 × 1500 ms = 3,0 s`, code `-NSPIRE_ERR_TIMEOUT`) lorsque la calculatrice est silencieuse (ex. app Ndless plein écran), tout en acceptant jusqu'à 10 paquets non-stream rapides.
  - `cx2_drain_disconnect()` : appelée automatiquement à la fin de `service_disconnect()`, vide `cx2_deferred_packet_size` et acquitte immédiatement (`packet_ack`) le paquet `0x40DE` émis par TI-OS en `< 25 ms`, éliminant les blocages de 4,5 s lors des rafales de touches `0x4042`.
- **`c_src/service.c`** :
  - `service_connect(handle, sid)` / `service_disconnect(handle)` : gestion des sessions NavNet, incrémentation inconditionnelle de `host_sid` et appel à `cx2_drain_disconnect(handle)`.
- **`c_src/services/screenshot.c`** :
  - `nspire_screenshot(handle, &img)` : implémentation complète du service `0x4024` avec buffer `1444` octets (`packet_max_datasize = 1440`), décodage RLE **16-bpp RGB565 par groupes de 4 octets (2 pixels)** pour CX / CX II ainsi que 4-bpp niveaux de gris, et conversion directe en pixels `RGB24` (`320 × 240 × 3` octets) + `nspire_image_free()`.
- **`c_src/services/remote.c`** :
  - `nspire_send_key(handle, code)` : injection clavier à distance sur le service `0x4042` (paquet d'amorce `01 00 00 80` suivi de la structure d'événement de 26 octets).
  - `nspire_echo(handle, in, in_len, out, out_max, &out_len)` : ping temps réel sur le service Echo `0x4002`.
  - `nspire_raw_service(handle, sid, tx, tx_len, rx, rx_max, &rx_len)` : échange générique sur n'importe quel service NavNet (`0x4001..0xFFFF`).

### 1.2 `crates/nspire-transport` (Worker USB, Clavier, PNG, RPC & CLI/MCP)
- **`src/lib.rs`** :
  - `NspireClient` : thread dédié unique `nspire-usb-worker` possédant la `NspireSession` (`rusb` + `nspire_handle_t`).
  - **Auto-guérison (`orphaned` + `busy: Arc<AtomicBool>`)** : si un appel dépasse le timeout pendant qu'une application Ndless occupe le CPU ARM, `orphaned` rejette immédiatement les requêtes concurrentes sans saturer la file `mpsc`, puis **se réarme automatiquement à `false`** dès que le worker USB termine son appel (`!self.busy`).
  - `NspireDeviceInfo` : expose les versions à 4 composantes (`major`, `minor / 10`, `minor % 10`, `build` → `6.4.0.74`), `hw_type`, `clock_speed`, `battery_status`, `is_charging`, `lcd_width/height/bpp`, `runlevel`, `ram_free/total` et `storage_free/total`.
- **`src/keys.rs`** :
  - `lookup_key(&str) -> Option<u32>` : table de plus de 120 touches TI-Nspire (`HOME`, `DOC`, `MENU`, `CTRL_MENU`, `ESC`, `ENTER`, `CLEAR`, flèches, touches trigonométriques/algébriques, `A-Z`, `SHIFT_A-Z`, `CTRL_A-Z`, `0-9`). Interdit `ON` et `CTRL_ON` pour ne jamais couper le lien USB.
  - `char_to_keycode(char) -> Option<u32>` : correspondance ASCII complète pour la frappe de texte et d'expressions mathématiques.
  - `encode_rgb24_png` / `decode_stored_png_rgb` / `is_ti_home_screen` : encodeur/décodeur PNG pur Rust sans dépendance externe (blocs DEFLATE `stored` RFC 1950/1951 + CRC32 + Adler32) et détecteur visuel de l'écran d'Accueil TI-OS (fond noir pur + barre supérieure gris anthracite).
- **`src/rpc.rs`** :
  - Protocole IPC local binaire préfixé par longueur (`u32 LE`) sur **`127.0.0.1:4061`** (`DEFAULT_RPC_ADDR`).
  - Variantes `RpcRequest` : `Status`, `Ping`, `Screenshot`, `SendKeys`, `ListDir`, `ReadFile`, `WriteFile`, `DeleteEntry`, `CreateDir`, `MoveEntry`, `RawService`, `InvalidateCache`.
- **`examples/nspire_ctl.rs`** (compilé en `tools/nspire-ctl.exe` et `tools/nspire.exe`) :
  - Détecte automatiquement `127.0.0.1:4061` (`Backend::Daemon`, 250 ms) avec repli direct USB (`Backend::Direct`) si `nspire-win.exe` est arrêté.
  - `ensure_ti_home()` : boucle fermée visuelle (`is_ti_home_screen`) évitant l'effet bascule de la touche `HOME` lorsqu'on est déjà sur l'Accueil.
  - `launch_tns_by_path()` : tri identique à l'affichage TI-OS (dossiers A–Z puis fichiers sans `.tns` A–Z), ouverture de `2 Parcourir`, remise à zéro déterministe de l'arbre (`LEFT × 6`, `UP × 4`, `ENTER` sur `Mes classeurs` → focus garanti sur l'enfant index 0) et descente exacte `0..pos` + `ENTER`.
  - `math_expr_to_steps()` : adapte automatiquement les expressions ASCII (`x^4-1`, `2^(n+1)+3`) à l'éditeur 2D MathPrint TI-OS en insérant `RIGHT` à la sortie de chaque exposant `^`.
  - `run_mcp_stdio()` : serveur MCP JSON-RPC 2.0 complet sur `stdin`/`stdout`, compatible à la fois JSON-par-ligne (MCP `2024-11-05+`, tolérant au BOM UTF-8 Windows `\u{FEFF}`) et `Content-Length` LSP.

### 1.3 `crates/nspire-vfs` (Cache VFS en RAM & Protection Bruit Windows)
- Cache d'arborescence (`TTL 30 s`), cache de lecture (`32 Mo` max) et tampon d'écriture (`stage_write` en RAM + `commit_file` unique à la fermeture).
- `volume_info_nonblocking()` : retourne instantanément les métriques mises en cache lorsque `client.is_busy()` est vrai, empêchant tout blocage de `Get-PSDrive` au lancement de PowerShell.
- `is_noise_path()` : bloque `desktop.ini`, `thumbs.db`, `autorun.inf`, les Alternate Data Streams NTFS (`:`) et surtout **`NspireLogs.zip`** (dont la lecture fait planter le service `0x4060` de la calculatrice).

### 1.4 `crates/nspire-win` (Hôte WinFsp `N:\` + Serveur RPC Embarqué)
- Utilise **`FileSystemHost::<NspireWinFs, FineGuard>`** (concurrence fine au lieu du verrou global `CoarseGuard`).
- **Ordre strict des verrous** dans `get_file_info()` et `cleanup()` : `context.state` (`std::sync::Mutex`, non réentrant) est toujours relâché **avant** d'itérer sur `self.open_handles` (en ignorant `id == context.id`), éliminant tout risque de self-deadlock kernel/WinFsp.
- Démarre `start_rpc_server(vfs.clone())` au lancement : chaque mutation RPC (`WriteFile`, `DeleteEntry`, `CreateDir`, `MoveEntry`) appelle `vfs.invalidate_all()` pour maintenir une cohérence immédiate avec l'Explorateur Windows `N:\`.

---

## 2. Compilation, Tests & Déploiement

### Prérequis Windows
- **WinFsp** (v2.1+) : `winget install WinFsp.WinFsp` (ou https://winfsp.dev/rel/)
- **Rust** (MSVC toolchain) : https://rustup.rs/
- **Visual Studio Build Tools C++** & **LLVM/Clang** (`LIBCLANG_PATH` pour `bindgen`)
- Calculatrice **TI-Nspire CX / CX II** branchée en USB (pilote WinUSB standard Windows)

### Installation Automatique (Recommandée)
Dans un terminal PowerShell **Administrateur** à la racine du dépôt :
```powershell
.\install.ps1
```
Ce script compile `nspire-win.exe` et `nspire.exe` / `nspire-ctl.exe` en release, copie `winfsp-x64.dll` à côté du démon, ajoute le dossier d'installation au `PATH` utilisateur et crée la tâche planifiée **`TI-Nspire-USB-Drive`** qui monte automatiquement **`N:\`** et le serveur RPC **`127.0.0.1:4061`**.

### Compiler les binaires release manuellement
Depuis `<repo-root>` :
```powershell
cargo build --release -p nspire-win
cargo build --release -p nspire-transport --example nspire_ctl
cargo test --release -p nspire-transport -p nspire-vfs
```

### Déployer une mise à jour dans `tools/` et redémarrer le service `N:\`
```powershell
Stop-ScheduledTask -TaskName "TI-Nspire-USB-Drive" -ErrorAction SilentlyContinue
Get-Process -Name "nspire-win" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 600

Copy-Item -Force .\target\release\nspire-win.exe <install-dir>\nspire-win.exe
Copy-Item -Force .\target\release\examples\nspire_ctl.exe <install-dir>\nspire-ctl.exe
Copy-Item -Force <install-dir>\nspire-ctl.exe <install-dir>\nspire.exe

Start-ScheduledTask -TaskName "TI-Nspire-USB-Drive"
```
> **Note DLL WinFsp** : `winfsp-x64.dll` doit toujours rester présent dans `<install-dir>\` à côté de `nspire-win.exe` car le compte `NT AUTHORITY\SYSTEM` n'a pas `C:\Program Files (x86)\WinFsp\bin` dans son `PATH` (évite l'erreur `1285 ERROR_DELAY_LOAD_FAILED`).
