use cnpj_bin::{leitor, status};

use std::path::PathBuf;

#[cfg(all(
    feature = "entrada-no-std",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
core::arch::global_asm!(
    include_str!("entrada.s"),
    offline = sym cnpj_offline::entry,
    static_crt = const cfg!(target_feature = "crt-static") as u8,
    non_pie = const cfg!(feature = "estatico-sem-pie") as u8,
    static_main = sym entry_static,
);

#[cfg(all(
    feature = "entrada-no-std",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
unsafe extern "C" fn entry_static(argc: i32, argv: *const *const core::ffi::c_char) -> i32 {
    let status = unsafe { cnpj_offline::entry(argc as usize, argv) };
    if status != -1 {
        return status;
    }
    unsafe extern "C" {
        #[link_name = "cnpj_rust_main"]
        fn rust_main(argc: i32, argv: *const *const core::ffi::c_char) -> i32;
    }
    unsafe { rust_main(argc, argv) }
}

fn discover(name: &str) -> Option<PathBuf> {
    let current = PathBuf::from(name);
    if current.is_file() {
        return Some(current);
    }
    let executable = std::env::current_exe().ok()?;
    let adjacent = executable.parent()?.join(name);
    adjacent.is_file().then_some(adjacent)
}

fn data(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut primary = None;
    let mut secondary = None;
    let mut keys = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--principal" => {
                primary = Some(PathBuf::from(args.next().ok_or("informe o principal")?))
            }
            "--anexo" => secondary = Some(PathBuf::from(args.next().ok_or("informe o anexo")?)),
            _ => keys.push(arg.clone()),
        }
    }
    let primary = primary
        .or_else(|| discover("principal.cnpj"))
        .or_else(|| discover("principal-rapido.cnpj"))
        .ok_or("principal indisponível; use situacao para consultar só com o executável")?;
    let mut command = vec![primary.to_str().ok_or("caminho inválido")?.to_owned()];
    let adjacent = primary.with_file_name(
        if primary.file_name() == Some("principal-rapido.cnpj".as_ref()) {
            "anexo-rapido.cnpj"
        } else {
            "anexo.cnpj"
        },
    );
    if let Some(secondary) = secondary.or_else(|| adjacent.is_file().then_some(adjacent)) {
        command.push("--anexo".to_owned());
        command.push(secondary.to_str().ok_or("caminho inválido")?.to_owned());
    }
    command.extend(keys);
    leitor::run(&command)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [first, rest @ ..] = args.as_slice() else {
        return Err(
            "uso: cnpj situacao CNPJ | dados [--principal ARQUIVO] [--anexo ARQUIVO] CNPJ".into(),
        );
    };
    if first == "dados" {
        return data(rest);
    }
    let keys = if first == "situacao" { rest } else { &args };
    status::run(keys)
}
