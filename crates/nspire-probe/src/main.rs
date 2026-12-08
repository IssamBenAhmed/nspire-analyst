use rusb::UsbContext;

const TI_VID: u16 = 0x0451;
const TI_CX2_PID: u16 = 0xE022;
const TI_CX1_PID: u16 = 0xE012;

fn main() {
    println!("=== NspireDrive Phase 1 Probe ===");

    // 1. Vérification du runtime WinFsp (non fatale pour diagnostiquer)
    let _fsp = match winfsp::winfsp_init() {
        Ok(init) => {
            println!("[OK] WinFsp initialise avec succes.");
            Some(init)
        }
        Err(e) => {
            println!("[ERR] Echec winfsp_init() : {e:?}");
            None
        }
    };

    // 2. Scan USB via libusb (vendored)
    let ctx = rusb::Context::new().expect("Impossible d'initialiser libusb");
    let devices = ctx.devices().expect("Impossible de lister les peripheriques USB");

    let mut found = false;
    for dev in devices.iter() {
        if let Ok(desc) = dev.device_descriptor() {
            if desc.vendor_id() == TI_VID
                && (desc.product_id() == TI_CX2_PID || desc.product_id() == TI_CX1_PID)
            {
                found = true;
                println!(
                    "[OK] Calculatrice detectee : VID={:04X} PID={:04X} (Bus {}, Addr {})",
                    desc.vendor_id(),
                    desc.product_id(),
                    dev.bus_number(),
                    dev.address()
                );

                match dev.open() {
                    Ok(handle) => {
                        let serial = handle
                            .read_serial_number_string_ascii(&desc)
                            .unwrap_or_else(|e| format!("<erreur: {e}>"));
                        let product = handle
                            .read_product_string_ascii(&desc)
                            .unwrap_or_else(|e| format!("<erreur: {e}>"));
                        println!("     Produit : {product}");
                        println!("     Serial  : {serial}");
                        match handle.claim_interface(0) {
                            Ok(_) => println!("[OK] Interface USB 0 reclamee via WinUSB !"),
                            Err(e) => println!("[ERR] Echec claim_interface(0) : {e}"),
                        }
                    }
                    Err(e) => println!("[ERR] Echec ouverture peripherique USB : {e}"),
                }
            }
        }
    }

    if !found {
        println!("[WARN] Aucune TI-Nspire (0451:E022 / 0451:E012) detectee. Verifie le cable et que l'ecran est allume.");
    }
}
