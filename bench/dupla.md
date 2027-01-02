# Par de arquivos com índices internos

O gerador usa exatamente dois arquivos de dados no diretório de saída. Cada arquivo deve ter menos de 2.000.000.000 bytes, incluindo seu índice. O principal reúne empresas, estabelecimentos e Simples, inclusive as datas de exclusão. O anexo contém as demais colunas dos estabelecimentos, os sócios e os catálogos associados. Os dois arquivos devem ser da mesma geração.

O campo CEP usa posições de 24 bits no catálogo ordenado, com representação para vazio e exceções literais. As datas usam posições de 16 bits com 372 posições por ano, código zero para `00000000` e escape literal. As listas de CNAEs secundários usam códigos de 16 bits associados ao catálogo do anexo. O gerador conserva a codificação anterior para listas não representáveis. O leitor limita a conversão textual aos intervalos solicitados para reduzir o trabalho por CNPJ.

## Gerar e consultar

Parta dos arquivos `principal.cnpj`, `anexo.cnpj` e `menor.cnpj` do [experimento de compressão](otimizacao.md) da mesma competência. A variante de 65.536 linhas dispensa `menor.cnpj`. Escolha um diretório de destino novo. O gerador usa arquivos temporários ao lado desse diretório e só disponibiliza o par quando os dois arquivos tiverem sido concluídos.

```sh
python3 bench/dupla.py tmp/otim tmp/data/cnaes.parquet tmp/dupla/veloz --linhas 32768
cargo build --release --locked --bin cnpj
target/release/cnpj dados --principal tmp/dupla/veloz/principal.cnpj 00074258000132
```

O leitor desta versão reconhece os novos marcadores. A release 0.0.2 publica o par de 32.768 linhas. Executáveis anteriores não conhecem as novas codificações.

## Conferência integral

No GitHub Actions, selecione **Verificação integral com Parquet** e **Run workflow**. Informe a competência do repositório público `neves/cnpj-parquet` e a tag do release deste repositório que contém o par correspondente. Os padrões são `2026-12` e `0.0.2`. O workflow também aceita chamadas via `workflow_call` com os mesmos parâmetros, `competencia` e `versao`.

O job baixa os 13 arquivos, valida os SHA-256 dos assets e confere o limite por arquivo CNPJ. A comparação percorre as tabelas por blocos, reconstrói os campos derivados e exige igualdade de cada valor com o Parquet, inclusive valores vazios, nulos, identificadores, ordem e contagens. O resumo inclui duração e linhas por tabela. A primeira divergência interrompe a execução. A compilação é feita sem bitmap.

Para executar com arquivos locais, use Python 3 com PyArrow e Rust estável. A variável `DUPLA` identifica o diretório com `principal.cnpj` e `anexo.cnpj`. A variável `PARQUETS` aponta para os 11 arquivos de origem.

```sh
DUPLA=tmp/dupla/veloz PARQUETS=tmp/data cargo test --release --locked \
  --no-default-features --features buscar --lib leitor::conferir::comparar_parquet \
  -- --exact --ignored --nocapture
```

O teste é explícito porque requer a base completa. Para repetir a preparação a partir dos releases, use `bash ci/baixar-verificacao.sh 2026-12 0.0.2 entrada/verificacao` e aponte as variáveis para `entrada/verificacao/par` e `entrada/verificacao/parquets`.

## Comparação de latência

A opção `--linhas` aceita 65.536, 32.768 e 8.192 linhas por bloco do anexo. Para o experimento abaixo os diretórios correspondentes foram nomeados `compacta`, `veloz` e `direta`. O benchmark alterna as variantes para os mesmos 200 CNPJs. Cada execução abre um processo e produz o JSON completo. O tempo frio é uma estimativa após solicitar o descarte das páginas dos arquivos de dados ao Linux. O tempo quente usa as duas repetições seguintes.

```sh
python3 bench/comparar.py target/release/cnpj tmp/data/estabelecimentos.parquet --frio \
  --par original tmp/principal.cnpj tmp/anexo.cnpj \
  --par anterior tmp/otim/principal.cnpj tmp/otim/anexo.cnpj \
  --par 65536 tmp/dupla/compacta/principal.cnpj tmp/dupla/compacta/anexo.cnpj \
  --par 32768 tmp/dupla/veloz/principal.cnpj tmp/dupla/veloz/anexo.cnpj \
  --par 8192 tmp/dupla/direta/principal.cnpj tmp/dupla/direta/anexo.cnpj
```
