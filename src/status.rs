use serde_json::json;

pub fn run(keys: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if keys.is_empty() {
        return Err("informe ao menos um CNPJ".into());
    }
    cnpj_offline::configure();
    for input in keys {
        let mut key = [0; 14];
        let (length, result) =
            cnpj_offline::query(input.as_bytes(), &mut key).ok_or("CNPJ inválido")?;
        let status = match result {
            1 => "ativo",
            2 => "inativo",
            _ => "ausente",
        };
        println!(
            "{}",
            json!({
                "consulta": std::str::from_utf8(&key[..length])?,
                "existe": result != 0,
                "status": status,
            })
        );
    }
    Ok(())
}
