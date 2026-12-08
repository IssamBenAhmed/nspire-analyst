//! Table complete des codes touches TI-Nspire (service NavNet 0x4042) et
//! encodeur PNG RGB24 autonome sans dependance externe.

pub fn lookup_key(name: &str) -> Option<u32> {
    let upper = name.trim().to_ascii_uppercase().replace('-', "_");
    // Code hexadecimal direct ex: 0x00CE00
    if let Some(hex) = upper.strip_prefix("0X") {
        if let Ok(v) = u32::from_str_radix(hex, 16) {
            if v <= 0xFF_FFFF && (v & 0xFF) == 0 {
                return Some(v);
            }
        }
    }
    Some(match upper.as_str() {
        "ESC" | "ESCAPE" => 0x1B9600,
        "CTRL_ESC" => 0x00EF00,
        "TAB" => 0x099500,
        "SHIFT_TAB" => 0x7C9500,
        "CTRL_TAB" => 0x00ED00,
        "HOME" => 0x00FD00,
        "CTRL_HOME" | "DOC" => 0x00FE00,
        "MENU" => 0x003600,
        "CTRL_MENU" => 0x00CE00,
        "CLICK" => 0x00AD00,
        "CTRL_CLICK" => 0x00AC00,
        "SHIFT_GRAB" => 0x00F900,
        "LEFT" => 0x000700,
        "SHIFT_LEFT" => 0x00F100,
        "CTRL_LEFT" => 0x00DA00,
        "RIGHT" => 0x002700,
        "SHIFT_RIGHT" => 0x00F200,
        "CTRL_RIGHT" => 0x00DB00,
        "UP" => 0x001700,
        "SHIFT_UP" => 0x00F300,
        "CTRL_UP" => 0x00DC00,
        "DOWN" => 0x003700,
        "SHIFT_DOWN" => 0x00F400,
        "CTRL_DOWN" => 0x00DD00,
        "ENTER" | "RETURN" => 0x0D1000,
        "CTRL_ENTER" | "APPROX" => 0x00A600,
        "BACKSPACE" | "BACK_SPACE" | "DEL" => 0x081500,
        "CLEAR" | "CTRL_BACKSPACE" | "CTRL_BACK_SPACE" => 0x00E300,
        "SPACE" => 0x202000,
        "CTRL_SPACE" => 0x00CD00,
        "NEWLINE" | "NEW_LINE" => 0x000A00,
        "EQUAL" | "=" => 0x3D7500,
        "CTRL_EQUAL" | "ASSIGN" => 0x00E900,
        "SUCH_THAT" | "|" => 0x7CED00,
        "VAR" => 0x00AF00,
        "CTRL_VAR" | "STO" => 0x00A800,
        "CATALOG" => 0x009100,
        "CTRL_CATALOG" => 0x00EE00,
        "TEMPLATES" | "CTRL_TIMES" => 0x00E100,
        "TRIG" => 0x007600,
        "PI" => 0x00A300,
        "IMAGINARY" => 0x00A200,
        "EXP" | "EE" => 0x00A400,
        "E_POWER" => 0x00A500,
        "LN" | "CTRL_E_POWER" => 0x00A900,
        "TEN_POWER" => 0x00EC00,
        "LOG" | "CTRL_TEN_POWER" => 0x009400,
        "SQUARE" => 0x009300,
        "SQRT" | "CTRL_SQUARE" => 0x009200,
        "POWER" | "^" => 0x5E9300,
        "CTRL_POWER" => 0x00EB00,
        "SIN" => 0x007400,
        "ASIN" | "CTRL_SIN" => 0x00E800,
        "COS" => 0x005400,
        "ACOS" | "CTRL_COS" => 0x00E600,
        "TAN" => 0x003400,
        "ATAN" | "CTRL_TAN" => 0x00E400,
        "LPAREN" | "(" => 0x285500,
        "LBRACKET" | "[" | "CTRL_LEFT_PARENTHESES" => 0x00E700,
        "RPAREN" | ")" => 0x293500,
        "RBRACKET" | "]" | "CTRL_RIGHT_PARENTHESES" => 0x00E500,
        "SLASH" | "/" => 0x2F1400,
        "FRAC" | "CTRL_SLASH" => 0x00E200,
        "TIMES" | "*" => 0x2A1300,
        "MINUS" | "-" => 0x2D1200,
        "PLUS" | "+" => 0x2B1100,
        "NEG" => 0xB13000,
        "POINT" | "." => 0x2E7000,
        "COMMA" | "," => 0x2CA000,
        "COLON" | ":" => 0x3A0100,
        "SEMICOLON" | ";" | "CTRL_COLON" => 0x3B0200,
        "QUOTE" | "\"" => 0x22A100,
        "QUESTION" | "?" => 0x3F0300,
        "LESS_THAN" | "<" => 0x3CA600,
        "GREATER_THAN" | ">" => 0x3E8600,
        "SAVE" | "CTRL_S" => 0x13C200,
        "INSERT_PAGE" | "CTRL_I" => 0x09B800,
        "CTRL_N" => 0x0EBD00,
        "CTRL_O" => 0x0FBE00,
        "CTRL_W" => 0x17C600,
        "CTRL_Z" => 0x1AC900,
        "CTRL_Y" => 0x19C800,
        "CTRL_C" => 0x03B200,
        "CTRL_V" => 0x16C500,
        "CTRL_X" => 0x18C700,
        "0" | "ZERO" => 0x305000,
        "1" | "ONE" => 0x317300,
        "2" | "TWO" => 0x325300,
        "3" | "THREE" => 0x333300,
        "4" | "FOUR" => 0x347200,
        "5" | "FIVE" => 0x355200,
        "6" | "SIX" => 0x363200,
        "7" | "SEVEN" => 0x377100,
        "8" | "EIGHT" => 0x385100,
        "9" | "NINE" => 0x393100,
        "A" => 0x616600, "B" => 0x624600, "C" => 0x632600, "D" => 0x648500,
        "E" => 0x656500, "F" => 0x664500, "G" => 0x672500, "H" => 0x688400,
        "I" => 0x696400, "J" => 0x6A4400, "K" => 0x6B2400, "L" => 0x6C8300,
        "M" => 0x6D6300, "N" => 0x6E4300, "O" => 0x6F2300, "P" => 0x708200,
        "Q" => 0x716200, "R" => 0x724200, "S" => 0x732200, "T" => 0x748100,
        "U" => 0x756100, "V" => 0x764100, "W" => 0x772100, "X" => 0x788000,
        "Y" => 0x796000, "Z" => 0x7A4000,
        "SHIFT_A" => 0x416600, "SHIFT_B" => 0x424600, "SHIFT_C" => 0x432600,
        "SHIFT_D" => 0x448500, "SHIFT_E" => 0x456500, "SHIFT_F" => 0x464500,
        "SHIFT_G" => 0x472500, "SHIFT_H" => 0x488400, "SHIFT_I" => 0x496400,
        "SHIFT_J" => 0x4A4400, "SHIFT_K" => 0x4B2400, "SHIFT_L" => 0x4C8300,
        "SHIFT_M" => 0x4D6300, "SHIFT_N" => 0x4E4300, "SHIFT_O" => 0x4F2300,
        "SHIFT_P" => 0x508200, "SHIFT_Q" => 0x516200, "SHIFT_R" => 0x524200,
        "SHIFT_S" => 0x532200, "SHIFT_T" => 0x548100, "SHIFT_U" => 0x556100,
        "SHIFT_V" => 0x564100, "SHIFT_W" => 0x572100, "SHIFT_X" => 0x588000,
        "SHIFT_Y" => 0x596000, "SHIFT_Z" => 0x5A4000,
        _ => return None,
    })
}

pub fn char_to_keycode(ch: char) -> Option<u32> {
    match ch {
        'a'..='z' => lookup_key(&ch.to_ascii_uppercase().to_string()),
        'A'..='Z' => lookup_key(&format!("SHIFT_{ch}")),
        '0'..='9' => lookup_key(&ch.to_string()),
        ' ' => Some(0x202000),
        '\n' | '\r' => Some(0x0D1000),
        '\t' => Some(0x099500),
        '=' => Some(0x3D7500),
        '+' => Some(0x2B1100),
        '-' => Some(0x2D1200),
        '*' => Some(0x2A1300),
        '/' => Some(0x2F1400),
        '^' => Some(0x5E9300),
        '(' => Some(0x285500),
        ')' => Some(0x293500),
        '[' => Some(0x00E700),
        ']' => Some(0x00E500),
        '.' => Some(0x2E7000),
        ',' => Some(0x2CA000),
        ':' => Some(0x3A0100),
        ';' => Some(0x3B0200),
        '"' => Some(0x22A100),
        '?' => Some(0x3F0300),
        '<' => Some(0x3CA600),
        '>' => Some(0x3E8600),
        '|' => Some(0x7CED00),
        '\'' => Some(0x27F500),
        '_' => Some(0x00CD00),
        _ => None,
    }
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in bytes {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encode des pixels RGB24 (width * height * 3) en image PNG standard valide.
pub fn encode_rgb24_png(width: u16, height: u16, rgb: &[u8]) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w * 3;
    let mut raw = Vec::with_capacity(h * (1 + row_bytes));
    for y in 0..h {
        raw.push(0); // filter: None
        let start = y * row_bytes;
        raw.extend_from_slice(&rgb[start..start + row_bytes]);
    }

    // Flux zlib avec blocs DEFLATE non compresses (100 % standard RFC 1950/1951)
    let mut z = Vec::with_capacity(raw.len() + 64);
    z.push(0x78);
    z.push(0x01);
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65535).collect()
    };
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        z.push(if is_last { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(z.len() + 128);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &z);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Extrait les pixels RGB24 d'un PNG encode par `encode_rgb24_png` (blocs DEFLATE stored).
pub fn decode_stored_png_rgb(png: &[u8]) -> Option<(u16, u16, Vec<u8>)> {
    if png.len() < 33 || &png[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    let mut w = 0u16;
    let mut h = 0u16;
    let mut idat = Vec::new();
    while pos + 12 <= png.len() {
        let len = u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
        let kind = &png[pos + 4..pos + 8];
        if pos + 12 + len > png.len() {
            return None;
        }
        let data = &png[pos + 8..pos + 8 + len];
        if kind == b"IHDR" && len >= 8 {
            w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as u16;
            h = u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as u16;
        } else if kind == b"IDAT" {
            idat.extend_from_slice(data);
        } else if kind == b"IEND" {
            break;
        }
        pos += 12 + len;
    }
    if w == 0 || h == 0 || idat.len() < 6 {
        return None;
    }
    // Decodage des blocs DEFLATE non compresses (stored blocks : BFINAL|00 + LEN + NLEN)
    let mut zpos = 2usize; // sauter l'en-tete zlib 78 01
    let mut raw = Vec::with_capacity((h as usize) * (1 + (w as usize) * 3));
    while zpos + 5 <= idat.len().saturating_sub(4) {
        let hdr = idat[zpos];
        if (hdr & 0x06) != 0 {
            return None;
        }
        let blen = u16::from_le_bytes([idat[zpos + 1], idat[zpos + 2]]) as usize;
        zpos += 5;
        if zpos + blen > idat.len().saturating_sub(4) {
            return None;
        }
        raw.extend_from_slice(&idat[zpos..zpos + blen]);
        zpos += blen;
        if (hdr & 0x01) != 0 {
            break;
        }
    }
    let row_bytes = (w as usize) * 3;
    if raw.len() != (h as usize) * (1 + row_bytes) {
        return None;
    }
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for y in 0..(h as usize) {
        let start = y * (1 + row_bytes) + 1;
        rgb.extend_from_slice(&raw[start..start + row_bytes]);
    }
    Some((w, h, rgb))
}

/// Detecte si l'ecran TI-OS 320x240 est actuellement sur l'Accueil (fond noir pur).
pub fn is_ti_home_screen(png: &[u8]) -> bool {
    let Some((w, h, rgb)) = decode_stored_png_rgb(png) else {
        return false;
    };
    if w < 320 || h < 240 {
        return false;
    }
    let is_black = |x: usize, y: usize| -> bool {
        let idx = (y * (w as usize) + x) * 3;
        rgb[idx] <= 8 && rgb[idx + 1] <= 8 && rgb[idx + 2] <= 8
    };
    let is_top_bar = |x: usize, y: usize| -> bool {
        let idx = (y * (w as usize) + x) * 3;
        (25..=90).contains(&rgb[idx])
            && (25..=90).contains(&rgb[idx + 1])
            && (25..=90).contains(&rgb[idx + 2])
    };
    // Sur l'Accueil TI-OS CX II : fond principal noir pur + barre superieure gris anthracite
    is_black(8, 120) && is_black(8, 220) && is_black(155, 160) && is_black(312, 160) && is_top_bar(80, 10)
}
