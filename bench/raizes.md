# Consulta por raiz do CNPJ

As duas organizações experimentais usam o mesmo executável e os mesmos Parquets. Cada diretório representa uma base completa. O arquivo `indice.json` guarda os nomes dos campos e a última raiz de cada parte. Mantenha-o junto dos arquivos numerados. Uma consulta abre o índice e só a parte correspondente à raiz. Não usa anexo externo.

Os cinco Parquets de entrada são `empresas`, `estabelecimentos`, `estabelecimentos-anexo`, `simples` e `socios`. O gerador exige as tabelas ordenadas por raiz numérica e as duas metades de estabelecimentos alinhadas por linha. Preserva todas as colunas dessas tabelas, inclusive os dados de sócios. As tabelas auxiliares de descrição de códigos não fazem parte do JSON de consulta.

- **Registro** (`CNPJREG1`) guarda, para cada raiz, os dados da empresa, matriz, filiais, Simples e sócios consecutivamente. O diretório do bloco informa os tamanhos para saltar até o registro.
- **Híbrido** (`CNPJCOL1`) reúne a mesma faixa de empresas em um bloco e comprime cada coluna separadamente. As contagens por raiz permitem localizar os campos da empresa e ignorar colunas de tabelas em que ela não possui linhas.

O gerador usa Zstd nível 3 nas duas variantes. A raiz fica uma vez no diretório de bloco. Os campos têm tamanho variável, com marcadores distintos para nulo e vazio. Se a matriz não é o primeiro estabelecimento no Parquet, o gerador a move para a frente e grava a posição para restaurar a ordem na saída. Não há corte de uma raiz entre partes. Cada bloco fecha ao atingir 2.048 raízes ou 4 MB de registros antes de iniciar outra raiz. O gerador contabiliza a assinatura, os blocos e o índice final para limitar cada parte a 2.000.000.000 bytes.

## Como reproduzir

Use Rust estável e Python 3 com PyArrow. Escolha um destino que ainda não exista.

```sh
cargo run --release --locked --no-default-features --features buscar \
  --example agrupar -- tmp/data tmp/raizes
cargo build --release --locked --bin cnpj
target/release/cnpj dados --principal tmp/raizes/registro 00074258000132
target/release/cnpj dados --principal tmp/raizes/coluna 00074258000132
python3 bench/verificar_raizes.py tmp/data tmp/raizes
python3 -m unittest discover -s bench -p test_raizes.py
```

A verificação percorre os diretórios de todos os blocos, confere a ordenação, os limites físicos e a igualdade entre índices, e compara os totais de linhas com o Parquet. A comparação campo a campo do JSON ocorre na amostra do benchmark. O teste sintético cobre matriz fora da primeira posição, filiais, sócios, DV divergente, raízes ausentes, nulos, texto vazio e texto longo.

Para incluir o [par compacto](otimizacao.md) no benchmark, informe os caminhos correspondentes à sua geração. A opção `--frio` requer Linux.

```sh
python3 bench/comparar.py target/release/cnpj tmp/data/estabelecimentos.parquet --frio \
  --par original tmp/principal.cnpj tmp/anexo.cnpj \
  --par compacto tmp/otim/principal.cnpj tmp/otim/anexo.cnpj \
  --diretorio registro tmp/raizes/registro \
  --diretorio coluna tmp/raizes/coluna
```

Cada variante é consultada em processo novo para os mesmos 200 CNPJs sorteados com semente fixa. A ordem das variantes muda a cada CNPJ. A primeira consulta solicita descarte das páginas de dados com `POSIX_FADV_DONTNEED`, sem garantia de que o kernel as descartou. As duas consultas seguintes medem o cache quente. O tempo de ponta a ponta inclui abertura, busca e produção do JSON. O campo interno `consulta_ms` fica fora da comparação de conteúdo.

## Resultados de 2026-12

Linux x86-64, Intel Core i3-7100, compilação release. As 2.400 execuções da rodada final retornaram o mesmo objeto `dados` para cada CNPJ. Os tempos abaixo estão em milissegundos. Os tamanhos incluem os índices.

| Organização | Bytes totais | Partes de dados | Mediana quente | P95 quente | Mediana fria estimada | P95 frio estimado |
|---|---:|---:|---:|---:|---:|---:|
| Original | 3.980.030.142 | 2 | 17,57 | 25,70 | 33,08 | 39,53 |
| Compacto | 3.883.905.474 | 2 | 11,43 | 16,25 | 20,88 | 24,46 |
| Registro | 7.074.176.407 | 4 | 2,29 | 2,44 | 4,32 | 4,61 |
| Híbrido | 6.025.139.828 | 4 | 2,31 | 2,59 | 4,32 | 4,70 |

O híbrido ocupa 1.049.036.579 bytes a menos que o formato por registro e 2.141.234.354 bytes a mais que o compacto. Os dois formatos novos preservam os campos de texto originais sem os dicionários e inferências especializados do par compacto. A comparação mede organizações completas, com tamanhos de bloco e codificações diferentes.

Os índices dos dois formatos cobrem 71.476.475 raízes únicas. Os totais de linhas conferidos com os Parquets foram 71.476.474 empresas, 74.791.845 estabelecimentos, 51.708.439 registros do Simples e 28.823.038 de sócios. As oito partes ficaram dentro do limite. A maior tem 1.999.999.372 bytes. Cada diretório também contém um índice de 958 bytes.
