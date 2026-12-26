//! Die Hülle jeder Cast-Nachricht: vier Byte Länge, dann Protobuf mit sechs Feldern. Dafür lohnt sich keine Bibliothek.

/// Mehr erlaubt das Protokoll nicht; alles darüber ist kein Cast-Gespräch.
pub const LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub source: String,
    pub to: String,
    pub namespace: String,
    pub payload: String,
}

/// Was ankam, war kein gültiges Gespräch; die Verbindung ist nicht mehr zu gebrauchen.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken;

/// Hängt eine Nachricht samt Länge an [out].
pub fn write(out: &mut Vec<u8>, message: &Message) {
    // Feld 1 (Version) und Feld 5 (Art: Text) sind 0.
    let mut body = vec![0x08, 0];
    let fields = [(2, &message.source), (3, &message.to), (4, &message.namespace)];
    for (field, value) in fields.into_iter().chain([(6, &message.payload)]) {
        if field == 6 {
            body.extend_from_slice(&[0x28, 0]);
        }
        body.push(field << 3 | 2);
        let mut length = value.len();
        while length > 0x7f {
            body.push(length as u8 | 0x80);
            length >>= 7;
        }
        body.push(length as u8);
        body.extend_from_slice(value.as_bytes());
    }
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
}

/// Nimmt die nächste vollständige Nachricht aus [inbox]; None, solange noch etwas fehlt.
pub fn read(inbox: &mut Vec<u8>) -> Result<Option<Message>, Broken> {
    let Some((head, rest)) = inbox.split_first_chunk::<4>() else { return Ok(None) };
    let length = u32::from_be_bytes(*head) as usize;
    if length > LIMIT {
        return Err(Broken);
    }
    let Some(body) = rest.get(..length) else { return Ok(None) };
    let message = decode(body).ok_or(Broken)?;
    inbox.drain(..4 + length);
    Ok(Some(message))
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (first, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn decode(mut bytes: &[u8]) -> Option<Message> {
    let mut message = Message::default();
    while !bytes.is_empty() {
        let key = varint(&mut bytes)?;
        match key & 7 {
            0 => {
                varint(&mut bytes)?;
            }
            2 => {
                let length = usize::try_from(varint(&mut bytes)?).ok()?;
                let (value, rest) = bytes.split_at_checked(length)?;
                bytes = rest;
                let text = || std::str::from_utf8(value).ok().map(str::to_owned);
                match key >> 3 {
                    2 => message.source = text()?,
                    3 => message.to = text()?,
                    4 => message.namespace = text()?,
                    6 => message.payload = text()?,
                    // Feld 7 sind rohe Bytes, etwa die Geräteprüfung von Google; damit fangen wir nichts an.
                    _ => {}
                }
            }
            _ => return None,
        }
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long() -> Message {
        Message { source: "sender-0".into(), to: "receiver-0".into(), namespace: "urn:x".into(), payload: "ü".repeat(300) }
    }

    #[test]
    fn reads_what_it_wrote_even_in_pieces() {
        let mut bytes = Vec::new();
        write(&mut bytes, &long());
        write(&mut bytes, &long());
        let mut inbox = Vec::new();
        let mut found = Vec::new();
        for byte in bytes {
            inbox.push(byte);
            found.extend(read(&mut inbox).unwrap());
        }
        assert_eq!(found, [long(), long()]);
        assert!(inbox.is_empty());
    }

    #[test]
    fn refuses_nonsense() {
        assert_eq!(read(&mut b"GET / HTTP/1.1\r\n".to_vec()), Err(Broken));
        // Ein Feld behauptet mehr Bytes, als da sind.
        assert_eq!(read(&mut vec![0, 0, 0, 2, 0x12, 0x7f]), Err(Broken));
        // Eine Zahl ohne Ende.
        assert_eq!(read(&mut [&[0, 0, 0, 11, 0x08][..], &[0xff; 10]].concat()), Err(Broken));
        // Kein gültiger Text.
        assert_eq!(read(&mut vec![0, 0, 0, 3, 0x12, 1, 0xff]), Err(Broken));
    }
}
