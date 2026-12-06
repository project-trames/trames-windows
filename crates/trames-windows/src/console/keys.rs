// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows Unicode console records become bytes for Runtime's original PTY.
use windows_sys::Win32::System::Console::*;
#[derive(Default)]
pub(super) struct Decoder {
    high: Option<u16>,
}
pub(super) struct Input {
    pub bytes: Vec<u8>,
    pub repeats: usize,
    pub size: Option<(u16, u16)>,
}
impl Decoder {
    fn unit(&mut self, unit: u16, bytes: &mut Vec<u8>) {
        if let Some(high) = self.high.take() {
            if (0xdc00..=0xdfff).contains(&unit) {
                let scalar =
                    0x10000 + ((u32::from(high) - 0xd800) << 10) + u32::from(unit) - 0xdc00;
                let mut utf8 = [0; 4];
                bytes.extend_from_slice(
                    char::from_u32(scalar)
                        .unwrap()
                        .encode_utf8(&mut utf8)
                        .as_bytes(),
                );
                return;
            }
            bytes.extend_from_slice("\u{fffd}".as_bytes());
        }
        if (0xd800..=0xdbff).contains(&unit) {
            self.high = Some(unit);
        } else {
            let mut utf8 = [0; 4];
            bytes.extend_from_slice(
                char::from_u32(u32::from(unit))
                    .unwrap_or('\u{fffd}')
                    .encode_utf8(&mut utf8)
                    .as_bytes(),
            );
        }
    }
    pub(super) fn text(&mut self, units: &[u16]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &unit in units {
            self.unit(unit, &mut bytes);
        }
        bytes
    }
    pub(super) fn record(&mut self, record: INPUT_RECORD) -> Input {
        let mut result = Input {
            bytes: Vec::new(),
            repeats: 1,
            size: None,
        };
        if u32::from(record.EventType) == WINDOW_BUFFER_SIZE_EVENT {
            let size = unsafe { record.Event.WindowBufferSizeEvent.dwSize };
            if size.X > 0 && size.Y > 0 {
                result.size = Some((size.Y as u16, size.X as u16));
            }
            return result;
        }
        if u32::from(record.EventType) != KEY_EVENT {
            return result;
        }
        let key = unsafe { record.Event.KeyEvent };
        if key.bKeyDown == 0 {
            return result;
        }
        result.repeats = usize::from(key.wRepeatCount.max(1));
        let shift = key.dwControlKeyState & SHIFT_PRESSED != 0;
        let alt = key.dwControlKeyState & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0;
        let control = key.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
        let modifier = 1 + u32::from(shift) + 2 * u32::from(alt) + 4 * u32::from(control);
        let arrow = match key.wVirtualKeyCode {
            0x25 => Some('D'),
            0x26 => Some('A'),
            0x27 => Some('C'),
            0x28 => Some('B'),
            0x24 => Some('H'),
            0x23 => Some('F'),
            _ => None,
        };
        if let Some(arrow) = arrow {
            result.bytes = if modifier == 1 {
                format!("\x1b[{arrow}")
            } else {
                format!("\x1b[1;{modifier}{arrow}")
            }
            .into_bytes();
            return result;
        }
        let tilde = match key.wVirtualKeyCode {
            0x21 => Some(5),
            0x22 => Some(6),
            0x2d => Some(2),
            0x2e => Some(3),
            0x74 => Some(15),
            0x75 => Some(17),
            0x76 => Some(18),
            0x77 => Some(19),
            0x78 => Some(20),
            0x79 => Some(21),
            0x7a => Some(23),
            0x7b => Some(24),
            _ => None,
        };
        if let Some(tilde) = tilde {
            result.bytes = if modifier == 1 {
                format!("\x1b[{tilde}~")
            } else {
                format!("\x1b[{tilde};{modifier}~")
            }
            .into_bytes();
            return result;
        }
        if (0x70..=0x73).contains(&key.wVirtualKeyCode) {
            let key =
                char::from_u32(u32::from(key.wVirtualKeyCode - 0x70) + u32::from('P')).unwrap();
            result.bytes = if modifier == 1 {
                format!("\x1bO{key}")
            } else {
                format!("\x1b[1;{modifier}{key}")
            }
            .into_bytes();
            return result;
        }
        if key.wVirtualKeyCode == 9 && shift {
            result.bytes = b"\x1b[Z".to_vec();
            return result;
        }
        if key.wVirtualKeyCode == 8 {
            result.bytes.push(if control { 23 } else { 127 });
        } else {
            let unit = unsafe { key.uChar.UnicodeChar };
            if unit != 0 {
                self.unit(unit, &mut result.bytes);
            } else if control && matches!(key.wVirtualKeyCode, 0x20 | 0x32) {
                result.bytes.push(0);
            }
        }
        // AltGr produces Unicode text rather than an additional Meta prefix.
        let altgr = key.dwControlKeyState & RIGHT_ALT_PRESSED != 0
            && key.dwControlKeyState & LEFT_CTRL_PRESSED != 0;
        if alt && !altgr && !result.bytes.is_empty() {
            result.bytes.insert(0, 27);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(vk: u16, unit: u16, flags: u32, repeat: u16) -> INPUT_RECORD {
        let mut key = KEY_EVENT_RECORD {
            bKeyDown: 1,
            wRepeatCount: repeat,
            wVirtualKeyCode: vk,
            dwControlKeyState: flags,
            ..Default::default()
        };
        key.uChar.UnicodeChar = unit;
        INPUT_RECORD {
            EventType: KEY_EVENT as u16,
            Event: INPUT_RECORD_0 { KeyEvent: key },
        }
    }
    #[test]
    fn unicode_surrogates_altgr_control_keys_and_function_modifiers_keep_original_input() {
        let mut decoder = Decoder::default();
        assert_eq!(decoder.record(key(0, 0x4e2d, 0, 2)).bytes, "中".as_bytes());
        assert!(decoder.text(&[0xd83d]).is_empty());
        assert_eq!(decoder.text(&[0xde80]), "🚀".as_bytes());
        let input = decoder.record(key(
            0,
            '€' as u16,
            RIGHT_ALT_PRESSED | LEFT_CTRL_PRESSED,
            65535,
        ));
        assert_eq!(input.bytes, "€".as_bytes());
        assert_eq!(input.repeats, 65535);
        assert_eq!(decoder.record(key(8, 8, 0, 1)).bytes, [127]);
        assert_eq!(
            decoder.record(key(0x25, 0, LEFT_CTRL_PRESSED, 1)).bytes,
            b"\x1b[1;5D"
        );
        assert_eq!(decoder.record(key(9, 9, SHIFT_PRESSED, 1)).bytes, b"\x1b[Z");
        assert_eq!(
            decoder.record(key(0x20, 0, LEFT_CTRL_PRESSED, 1)).bytes,
            [0]
        );
    }
}
