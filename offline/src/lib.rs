#![no_std]

mod bitmap;

use core::ffi::{CStr, c_char};

pub fn configure() {
    bitmap::configure();
}

pub fn query(input: &[u8], key: &mut [u8; 14]) -> Option<(usize, u8)> {
    let mut len = 0;
    for &byte in input {
        if matches!(byte, b'.' | b'/' | b'-') {
            continue;
        }
        if !byte.is_ascii_alphanumeric() || len == key.len() {
            return None;
        }
        key[len] = byte.to_ascii_uppercase();
        len += 1;
    }
    if !matches!(len, 8 | 12 | 14) {
        return None;
    }
    let mut number = 0u64;
    for &byte in &key[..len] {
        if !byte.is_ascii_digit() {
            return Some((len, 0));
        }
        number = number * 10 + u64::from(byte - b'0');
    }
    if len == 8 {
        return Some((len, bitmap::consulta(number as usize, 0)));
    }
    let base = if len == 14 {
        if bitmap::dv(number / 100) != number % 100 {
            return Some((len, 0));
        }
        number / 100
    } else {
        number
    } as usize;
    let order = base % 10000;
    Some((
        len,
        if order == 0 {
            0
        } else {
            bitmap::consulta(base / 10000, order)
        },
    ))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn write_all(fd: usize, mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        let result: isize;
        unsafe {
            core::arch::asm!(
                "syscall",
                inlateout("rax") 1isize => result,
                in("rdi") fd, in("rsi") bytes.as_ptr(), in("rdx") bytes.len(),
                lateout("rcx") _, lateout("r11") _, options(nostack),
            );
        }
        if result == -4 {
            continue;
        }
        if result <= 0 {
            return false;
        }
        bytes = &bytes[result as usize..];
    }
    true
}

/// Returns -1 to hand the original arguments to the standard runtime.
///
/// # Safety
/// The caller passes the argc/argv pair supplied by the Linux process entry ABI.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub unsafe extern "C" fn entry(argc: usize, argv: *const *const c_char) -> i32 {
    if argc < 2 {
        return -1;
    }
    let arg = |position: usize| unsafe { CStr::from_ptr(*argv.add(position)).to_bytes() };
    let first = arg(1);
    if first == b"dados" {
        return -1;
    }
    let from = if first == b"situacao" { 2 } else { 1 };
    if from >= argc {
        let _ = write_all(2, b"Informe ao menos um CNPJ.\n");
        return 2;
    }
    configure();
    for i in from..argc {
        let mut key = [0; 14];
        let Some((len, status)) = query(arg(i), &mut key) else {
            let _ = write_all(2, b"CNPJ invalido.\n");
            return 2;
        };
        let suffix: &[u8] = match status {
            1 => b"\",\"existe\":true,\"status\":\"ativo\"}\n",
            2 => b"\",\"existe\":true,\"status\":\"inativo\"}\n",
            _ => b"\",\"existe\":false,\"status\":\"ausente\"}\n",
        };
        let parts: [&[u8]; 3] = [b"{\"consulta\":\"", &key[..len], suffix];
        let mut output = [0; 80];
        let mut end = 0;
        for part in parts {
            output[end..end + part.len()].copy_from_slice(part);
            end += part.len();
        }
        if !write_all(1, &output[..end]) {
            return 2;
        }
    }
    0
}
