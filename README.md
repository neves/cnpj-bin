# cnpj-bin

Consulta local da competência **2026-12**. O executável `cnpj` reúne o verificador offline baseado no bitmap CNPJMIX1 e o leitor da base CNPJ em binário. Os executáveis opcionais `cnpj-verificar` e `cnpj-buscar` trazem cada função em separado.

## Compilar

Requer Rust estável e Linux. Para a consulta offline, disponibilize o bitmap original em `tmp/cnpj.bitmap` ou informe seu caminho absoluto em `CNPJ_BITMAP`. O build confere o SHA-256 da competência antes de embutir o bitmap. Para obter o asset do repositório de origem, use uma sessão do GitHub CLI com acesso à release.

```sh
gh release download 2026-12 --repo neves/cnpj-bitmap --pattern cnpj.bitmap --dir tmp
cargo build --release --locked --bin cnpj
```

Para produzir os executáveis em separado:

```sh
cargo build --release --locked --no-default-features --features verificar --bin cnpj-verificar
cargo build --release --locked --no-default-features --features buscar --bin cnpj-buscar
```

A build de `cnpj-buscar` funciona sem o bitmap. A variante estática PIE selecionada no experimento usa uma entrada `no_std` para a consulta offline e leitura aleatória do bitmap. Requer GNU libc e o alvo Linux x86-64.

```sh
RUSTFLAGS='-C target-feature=+crt-static' cargo build --release --locked \
  --target x86_64-unknown-linux-gnu --bin cnpj --features entrada-no-std,layout-aleatorio
```

## Consultar

```sh
target/release/cnpj situacao 00.074.258/0001-32
target/release/cnpj-verificar 00.074.258/0001-32
target/release/cnpj dados --principal tmp/principal-rapido.cnpj \
  --anexo tmp/anexo-rapido.cnpj 00.074.258/0001-32
target/release/cnpj-buscar tmp/principal-rapido.cnpj \
  --anexo tmp/anexo-rapido.cnpj 00.074.258/0001-32
```

O modo offline retorna JSON com `consulta`, `existe` e `status` (`ativo`, `inativo` ou `ausente`). Aceita raiz de oito dígitos, base de doze ou CNPJ de catorze, com ou sem máscara. Uma raiz é ativa se pelo menos um estabelecimento estiver ativo. O CNPJ completo exige DV correto.

O modo `dados` retorna o cadastro exato da competência. Sem caminhos explícitos, procura `principal-rapido.cnpj` no diretório atual e junto ao executável. Se `anexo-rapido.cnpj` estiver junto ao principal, inclui os campos adicionais. O leitor funciona com o principal sozinho e consulta o anexo usando o CEP e a posição da raiz do principal. Use arquivos da mesma competência.

| Arquivo da competência 2026-12 | Conteúdo | Bytes |
|---|---|---:|
| `principal-rapido.cnpj` | Empresas, situação cadastral, CNAE principal, nome fantasia, CEP, bairro e opções e datas de opção de Simples/MEI | 1.994.986.556 |
| `anexo-rapido.cnpj` | Endereço detalhado, contato, CNAEs secundários, sócios e datas de exclusão de Simples/MEI | 1.985.043.586 |

## Estrutura do repositório

- `src/main.rs` reúne a consulta offline e a consulta de dados. `src/entrada.s` define a entrada opcional para Linux x86-64.
- `src/status.rs` formata a situação cadastral. `offline/` contém o decodificador CNPJMIX1 e verifica o bitmap durante o build.
- `src/leitor.rs` lê o principal e o anexo. `src/bin/` expõe as funções em executáveis separados.
- `tests/` verifica os três modos com os alvos habilitados. `bench/` contém as medições offline e de busca completa.
- Arquivos binários de dados, bitmap local e artefatos de build ficam fora do Git.

```sh
cargo test --locked --features verificar,buscar
cargo test --locked --no-default-features --features buscar
```

Os testes sem bitmap são executados no CI. Para medir os arquivos da competência, use os scripts em `bench/` com os Parquets de referência e PyArrow, NumPy e Python disponíveis. O benchmark frio usa `POSIX_FADV_DONTNEED` no Linux.

```sh
python bench/offline.py target/release/cnpj tmp/data/estabelecimentos.parquet
python bench/completo.py tmp/data tmp/principal-rapido.cnpj \
  --anexo tmp/anexo-rapido.cnpj --buscar target/release/cnpj \
  --modo-dados --cache-frio --esfriar-executavel
```

No workspace da consolidação, as versões e os relatórios experimentais foram arquivados em `tmp/arquivo-repo/`. Essa pasta é local e fica fora do Git.
