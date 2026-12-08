use std::time::Instant;
use nspire_transport::{NspireClient, NspireEntryType, TransportConfig};

fn main() {
    println!("=== NspireDrive Phase 2H Smoke Test ===");

    {
        println!("-- Session 1 --");
        let client = NspireClient::start(TransportConfig::default());

        let t1 = Instant::now();
        match client.list_dir("/") {
            Ok(entries) => {
                println!("[OK] Racine '/' ({} entrees, {:?}) :", entries.len(), t1.elapsed());
                let mut first_file = None;
                for e in &entries {
                    let tag = match e.entry_type {
                        NspireEntryType::Directory => "<DIR> ",
                        NspireEntryType::File => "<FILE>",
                    };
                    println!("  {tag} {:40} ({} octets, date={})", e.name, e.size, e.date);
                    if e.entry_type == NspireEntryType::File && first_file.is_none() {
                        first_file = Some(format!("/{}", e.name));
                    }
                }
                if let Some(path) = first_file {
                    let t2 = Instant::now();
                    match client.stat(&path) {
                        Ok(st) => println!("[OK] stat({path}) -> {} octets ({:?})", st.size, t2.elapsed()),
                        Err(e) => println!("[ERR] stat({path}) -> {e} ({:?})", t2.elapsed()),
                    }
                }
            }
            Err(e) => {
                eprintln!("[ERR] list_dir('/') echoue apres {:?} : {e}", t1.elapsed());
            }
        }

        let t0 = Instant::now();
        match client.device_info() {
            Ok(info) => {
                println!("[OK] device_info ({:?}) :", t0.elapsed());
                println!("     Nom      : {}", info.device_name);
                println!("     ID       : {}", info.electronic_id);
                println!("     OS       : {}", info.os_version);
                println!("     Stockage : {} / {} octets libres", info.storage_free, info.storage_total);
            }
            Err(e) => {
                eprintln!("[WARN] device_info echoue apres {:?} : {e}", t0.elapsed());
            }
        }
    }

    println!("-- Session 2 (test reconnexion sans debrancher) --");
    let client2 = NspireClient::start(TransportConfig::default());
    let t3 = Instant::now();
    match client2.list_dir("/") {
        Ok(entries) => println!("[OK] Session 2 list_dir('/') -> {} entrees ({:?})", entries.len(), t3.elapsed()),
        Err(e) => {
            eprintln!("[ERR] Session 2 list_dir('/') echoue apres {:?} : {e}", t3.elapsed());
            std::process::exit(1);
        }
    }
}
