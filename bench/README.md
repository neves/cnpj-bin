# Benchmark de consulta CNPJ

Parquets da competência 2026-12, Intel Core i3-7100, SSD com Btrfs, Linux x86-64. Binários compilados com `cargo build --release --locked`. A linha de base da primeira rodada foi medida no commit `ffcfee8`.

Cada opção executou três rodadas com os mesmos nove CNPJs, distribuídos ao longo do Parquet de estabelecimentos. Para o cache frio, o script solicita ao Linux que descarte as páginas do executável e dos Parquets com `POSIX_FADV_DONTNEED`. O descarte é uma solicitação ao kernel e a residência das páginas não foi verificada. A consulta quente repete imediatamente o mesmo CNPJ em um novo processo. A latência inclui criação do processo, consulta e escrita do JSON em `/dev/null`. O RSS vem de `wait4`.

## Primeira rodada

| Opção | Cache | Média (ms) | Mediana (ms) | P95 (ms) | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base | Frio | 806,3 | 808,5 | 930,8 | 27.540 | 28.468 | 2.606.032 |
| Linha de base | Quente | 677,0 | 694,4 | 786,4 | 27.544 | 28.576 | 2.606.032 |
| Estatísticas Parquet | Frio | 565,9 | 578,6 | 719,2 | 26.572 | 28.064 | 2.607.776 |
| Estatísticas Parquet | Quente | 523,1 | 542,8 | 637,7 | 26.780 | 28.068 | 2.607.776 |
| Estatísticas e leitura seletiva | Frio | 158,5 | 159,5 | 179,8 | 23.404 | 25.448 | 2.688.064 |
| Estatísticas e leitura seletiva | Quente | 116,0 | 113,1 | 134,5 | 23.400 | 25.460 | 2.688.064 |

A versão final usa os limites registrados nos metadados para eliminar grupos de linhas. Quando o Parquet não traz o limite inferior, ela lê a primeira raiz do grupo. Nos grupos candidatos, lê a coluna de raízes e usa a ordenação para encontrar o intervalo de interesse. As demais colunas e o anexo são lidos somente nas posições selecionadas.

## Segunda rodada

A leitura seletiva de `c92d47e` foi medida novamente como linha de base, com os mesmos Parquets, CNPJs e procedimento.

| Opção | Cache | Média (ms) | Mediana (ms) | P95 (ms) | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base `c92d47e` | Frio | 155,0 | 157,1 | 176,3 | 23.328 | 25.328 | 2.688.064 |
| Linha de base `c92d47e` | Quente | 116,6 | 113,8 | 136,5 | 23.344 | 25.312 | 2.688.064 |
| Quatro threads, leitura por grupo | Frio | 114,1 | 113,7 | 140,6 | 45.820 | 51.908 | 2.745.824 |
| Quatro threads, leitura por grupo | Quente | 89,0 | 84,4 | 113,5 | 50.100 | 52.064 | 2.745.824 |
| Uma thread, leitura em lotes | Frio | 148,9 | 149,0 | 170,9 | 19.632 | 19.876 | 2.688.304 |
| Uma thread, leitura em lotes | Quente | 111,1 | 107,5 | 134,3 | 19.680 | 19.888 | 2.688.304 |
| Duas threads, leitura em lotes | Frio | 122,5 | 123,1 | 138,1 | 24.852 | 26.288 | 2.740.512 |
| Duas threads, leitura em lotes | Quente | 86,4 | 84,1 | 101,1 | 25.268 | 27.188 | 2.740.512 |

A versão escolhida lê a coluna de raízes em lotes de até 8.192 linhas e para ao ultrapassar a raiz solicitada. Depois de encontrar o estabelecimento, consulta empresas e Simples numa thread enquanto a principal lê o anexo e os sócios. Essa combinação teve o menor P95 nos dois regimes, com RSS mediano próximo ao da linha de base.

## Terceira rodada

As consultas de empresas, sócios e Simples começam enquanto a thread principal procura o estabelecimento. Os Parquets e a amostra continuam iguais. A meta foi avaliada sobre cada execução, com latência estritamente abaixo de 100 ms.

| Opção | Cache | Média (ms) | P95 (ms) | Máximo (ms) | Abaixo de 100 ms | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base a8440f0 | Frio | 128,4 | 165,9 | 186,0 | 2/27 | 24868 | 26264 | 2740512 |
| Linha de base a8440f0 | Quente | 89,2 | 109,2 | 119,3 | 20/27 | 25248 | 27248 | 2740512 |
| Três threads antecipadas | Frio | 101,4 | 122,2 | 135,0 | 12/27 | 26596 | 27900 | 2744928 |
| Três threads antecipadas | Quente | 78,2 | 89,0 | 90,5 | 27/27 | 26604 | 28020 | 2744928 |
| Três threads antecipadas com LTO | Frio | 102,8 | 123,6 | 124,5 | 12/27 | 26476 | 28076 | 2430704 |
| Três threads antecipadas com LTO | Quente | 76,9 | 91,8 | 92,6 | 27/27 | 26484 | 28060 | 2430704 |
| Quatro threads antecipadas | Frio | 98,3 | 107,8 | 107,8 | 13/27 | 29064 | 33296 | 2747344 |
| Quatro threads antecipadas | Quente | 75,3 | 87,6 | 88,1 | 27/27 | 29464 | 31848 | 2747344 |
| Quatro threads antecipadas com LTO | Frio | 104,2 | 113,4 | 113,7 | 7/27 | 29028 | 31752 | 2431048 |
| Quatro threads antecipadas com LTO | Quente | 78,8 | 94,0 | 112,5 | 26/27 | 29440 | 32416 | 2431048 |

A versão escolhida usa quatro threads com o perfil de compilação padrão. Teve o menor pior caso nos dois regimes. A variante LTO usou `CARGO_PROFILE_RELEASE_LTO=thin` e `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`. O experimento mede CNPJs completos da amostra. Consultas por raiz podem retornar milhares de estabelecimentos.

Para repetir a medição, use Python 3 em Linux e os Parquets da competência 2026-12.

```sh
mise exec -- cargo build --release --locked
python3 bench/medir.py target/release/cnpj
```

## Verificação após ampliar a cobertura

A versão com 100% de cobertura de regiões mantém as quatro threads antecipadas. Ela compartilha a leitura de raízes e usa o leitor seletivo também nas tabelas de domínio. Em duas rodadas completas, as médias ficaram entre 106,4 e 115,4 ms a frio e entre 78,6 e 88,0 ms a quente. O limite de 100 ms foi atendido por 4 a 7 de 27 consultas a frio e por 21 a 27 de 27 a quente. O binário medido tem 2.701.032 bytes. A versão anterior (`935621e`) repetiu médias de 100,5 ms a frio e 77,2 ms a quente nesta sessão.

## Tempos por etapa

```sh
CNPJ_PROFILE=1 mise cnpj 00000000000191 > resultado.json 2> perfil.json
```

O perfil é um JSON em stderr com uma entrada por etapa e tabela. `inicio_ms` é o deslocamento desde o início do processo e `duracao_ms` é o tempo decorrido na etapa. Compare ambos para identificar as leituras paralelas que terminam por último. Somar as durações conta sobreposições entre threads. `consulta` mede a consulta completa, e `renderizar_json` e `escrever_stdout` medem a saída separadamente. O perfil inclui as etapas concluídas em consultas com erro, junto do diagnóstico de erro em stderr.

## Experimentos descartados para a meta de 50 ms

A versão de referência é `f8578d8`. Ela lê os Parquets originais sem índice auxiliar. Foram usadas 27 consultas por regime de cache, com os mesmos CNPJs das rodadas anteriores. A medição a frio do índice auxiliar também solicitou ao Linux o descarte das páginas do próprio índice.

| Opção | Média a frio (ms) | Média a quente (ms) | P95 a frio (ms) | P95 a quente (ms) | Consultas abaixo de 50 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Referência sem índice | 102,6 | 79,3 | 117,0 | 90,5 | 0/54 |
| Índice auxiliar exato de 90,85 MB | 92,7 | 69,2 | 106,7 | 81,4 | 0/54 |

- **Índice esparso embutido.** Uma amostra a cada 4.096 linhas de estabelecimentos ocupou 74 KiB e economizou cerca de 1 ms na média. Adensar para uma amostra a cada 1.024 linhas nas quatro tabelas grandes ocupou 893 KB. As médias ficaram em 100,1 ms a frio e 77,4 ms a quente, frente a 101,6 ms e 77,9 ms na referência daquela rodada.
- **Índice auxiliar exato.** O arquivo de 90.850.008 bytes mapeou cada raiz ao intervalo exato de linhas em estabelecimentos, empresas, sócios e Simples. Pulou a leitura das colunas de chave e reduziu a média, mas o pior caso continuou em 107,1 ms a frio e 83,2 ms a quente. O conteúdo do JSON ainda precisava ser lido e descomprimido dos Parquets.
- **Metadados embutidos e índices de página.** Os rodapés comprimidos ocuparam 730 KB. Usar os índices de página de empresas, sócios e Simples junto dos rodapés ficou em 102,5 ms a frio e 82,2 ms a quente na média, com RSS mediano de aproximadamente 47 MiB. As páginas necessárias continuaram sendo decodificadas.
- **Decodificação paralela por coluna.** Repartir as colunas entre dois ou quatro trabalhadores, além das threads que já consultam as tabelas em paralelo, piorou as médias. Os dois trabalhadores mediram 123,1 ms a frio e 80,2 ms a quente. Os quatro mediram 121,4 ms e 82,5 ms. O controle com leitura posicional e um trabalhador mediu 101,1 ms e 78,3 ms.

Para a meta de 50 ms, um índice que só localiza linhas já foi testado até o ponto de eliminar toda a busca pelas chaves. A leitura e a descompressão das páginas que fornecem o JSON continuam no caminho crítico. A versão publicada segue com os Parquets originais e sem os índices dos protótipos.
