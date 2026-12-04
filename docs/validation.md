# Validação do protótipo de vídeo

Ensaios locais de 3 de dezembro de 2026. Release arm64 no Mac M1 com macOS 26.6.2, SDK 26.5 e Rust 1.99.0. A janela usou Metal via wgpu 30.0.2 em Bgra8Unorm, FIFO e profundidade solicitada de um frame. O executável limita a uma submissão em voo na aplicação. As rodadas curtas incluem início e encerramento de sessão.

## Captura e apresentação no macOS

| Fonte | Duração | Recebidos / submetidos | Substituídos na mailbox | Chegada → submissão p50 / p95 / p99 (ms) |
| --- | ---: | ---: | ---: | --- |
| [Câmera 1280×720 NV12, 30 fps](validation/facetime-720p30.txt) | 20 s | 602 / 599 | 2 | <0,875 / <2,500 / <2,625 |
| [Câmera 640×480 NV12, 30 fps](validation/facetime-480p30.txt) | 15 s | 450 / 425 | 24 | <0,500 / <1,750 / <1,875 |
| [Sintético NV12 1280×720, 60 fps, barra visível](validation/synthetic-nv12.txt) | 20 s | 1202 / 1198 | 3 | <13,875 / <16,250 / <17,000 |
| [Sintético NV12 1280×720, 60 fps, barra recolhida](validation/synthetic-nv12-hidden.txt) | 20 s | 1202 / 1198 | 3 | <10,250 / <12,500 / <13,375 |
| [Sintético YUY2 1280×720, 60 fps](validation/synthetic-yuy2.txt) | 12 s | 721 / 717 | 3 | <11,625 / <13,750 / <14,375 |
| [Sintético UYVY 1280×720, 60 fps](validation/synthetic-uyvy.txt) | 12 s | 721 / 718 | 2 | <10,375 / <13,625 / <14,750 |

Os dois modos da FaceTime foram [enumerados](validation/avfoundation-modes.txt) e confirmados após a abertura. Os samples trouxeram matriz BT.709 em 720p e BT.601 em 480p, faixa limitada e strides de 1280 e 640 bytes, respectivamente. A combinação de preset de resolução, saída nativa e lock de configuração durante a captura permitiu abrir 480p nesta bancada. A tentativa inicial de 480p foi recusada quando o driver manteve 720p. A primeira rodada de 15 s em 480p mostrou 24 substituições na mailbox. A comparação posterior de 30 s está abaixo.

Em 720p30, o p95 foi inferior a 0,625 ms no callback, 0,500 ms na cópia de planos, 0,875 ms na chamada de upload e 5,875 ms da chegada até a conclusão observada da GPU. Os limites vêm de buckets com largura de 0,125 ms. O ponto inicial é a entrada no callback. O processamento anterior ao callback e o instante em que o pixel aparece ficam fora da medição.

Nas duas rodadas NV12 sintéticas de 60 fps, a barra usou a mesma superfície e o caminho de vídeo fez o mesmo número de uploads e submissões. Houve variação na espera pela superfície, com p95 inferior a 11,875 ms com a barra visível e 10,625 ms com a barra recolhida. Duas rodadas curtas dão referência de integração. A medição do custo isolado dos controles pede repetição com refresh, fase e carga controlados.

## Comparação da captura NV12 por IOSurface

No mesmo Mac M1 e na mesma janela FIFO com a barra visível, alternamos `--video-path upload` e `--video-path iosurface`. Em 720p30 foram três rodadas de 45 s por caminho, com a ordem invertida no segundo par. Em 480p30 foi uma rodada de 30 s por caminho. As rodadas incluem a abertura e o encerramento da captura. O início da série coincidiu com checagens de compilação e testes locais.

| Modo | Rodada e caminho | Recebidos / submetidos | Substituídos na mailbox | Chegada → submissão p50 / p95 / p99 (ms) |
| --- | --- | ---: | ---: | --- |
| 720p30 | [1 · upload](validation/iosurface/720-1-upload.txt) | 1356 / 1348 | 7 | <1,625 / <2,500 / <5,000 |
| 720p30 | [1 · IOSurface](validation/iosurface/720-1-iosurface.txt) | 1355 / 1271 | 83 | <1,125 / <14,250 / <17,000 |
| 720p30 | [2 · upload](validation/iosurface/720-2-upload.txt) | 1357 / 1350 | 6 | <2,125 / <4,000 / <7,750 |
| 720p30 | [2 · IOSurface](validation/iosurface/720-2-iosurface.txt) | 1359 / 1349 | 9 | <1,125 / <3,750 / <9,000 |
| 720p30 | [3 · upload](validation/iosurface/720-3-upload.txt) | 1353 / 1350 | 2 | <2,500 / <2,750 / <3,125 |
| 720p30 | [3 · IOSurface](validation/iosurface/720-3-iosurface.txt) | 1352 / 1350 | 1 | <1,500 / <1,625 / <1,750 |
| 480p30 | [1 · upload](validation/iosurface/480-1-upload.txt) | 901 / 900 | 0 | <1,750 / <2,000 / <2,125 |
| 480p30 | [1 · IOSurface](validation/iosurface/480-1-iosurface.txt) | 903 / 900 | 2 | <1,375 / <1,500 / <1,625 |

Em 720p30, a importação dos planos teve p95 abaixo de 0,375 ms nas três rodadas. Cada rodada IOSurface registrou zero bytes de cópia e upload de pixels de vídeo pelo PlayPort. Nas rodadas com upload, os contadores ficaram em torno de 1,87 GB copiados e 1,86 GB enviados às texturas por rodada de 45 s. O pico observado foi de três imagens IOSurface retidas. Ao encerrar, o aplicativo liberou todas as imagens e o AVFoundation reportou zero descartes por falta de buffers.

Na rodada IOSurface com 83 substituições, o p95 da espera para obter o drawable ficou abaixo de 12,875 ms. Nos outros cinco ensaios de 720p30, esse limite ficou entre 0,125 e 0,250 ms. O upload segue como padrão pela menor variação de p95 entre as rodadas. A opção IOSurface fica disponível para repetir a comparação em placas externas. Os percentis medidos terminam na submissão ou na conclusão observada da GPU. A medição até a tela segue pendente.

Em 480p30, ambos os caminhos submeteram 900 quadros. O upload teve zero substituições na mailbox e o IOSurface teve duas nesta repetição de 30 s.

Para repetir uma rodada, use o índice de modo mostrado por `--list` e alterne os caminhos.

```sh
target/release/playport --capture 0 0 --video-path upload --seconds 45 --report 720-upload.txt
target/release/playport --capture 0 0 --video-path iosurface --seconds 45 --report 720-iosurface.txt
```

## Verificações automatizadas

- Rustfmt e Clippy passaram no macOS Apple Silicon. Clippy também passou por compilação cruzada para Windows x64 MSVC. A checagem do macOS Intel passou para o alvo x86_64.
- Os quatro testes passaram no Mac. Os testes de CPU verificaram FPS racional e rejeição de planos truncados. O teste de renderização leu pixels da GPU nos três layouts, com faixa completa e limitada, saída UNORM e sRGB, e tolerância de dois códigos RGB de 8 bits.
- A prova de interoperabilidade criou um CVPixelBuffer NV12 sintético com IOSurface, importou os dois planos com CVMetalTextureCache no mesmo MTLDevice usado pelo wgpu e conferiu os pixels após a conclusão da GPU. O teste usa o mesmo importador da captura ao vivo e verifica a orientação vertical, a ordem dos canais e a liberação da imagem na conclusão observada da GPU.
- O build release do macOS executou o modo sintético, enumerou a câmera integrada, negociou os dois modos e gerou relatórios locais. O aparelho integrado serviu para validar AVFoundation. A matriz com placas HDMI segue pendente.

Para repetir as verificações no Mac, execute os comandos abaixo.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored
cargo build --release --locked
target/release/playport --list
target/release/playport --capture 0 0 --seconds 20 --report camera-720p.txt
target/release/playport --capture 0 1 --seconds 15 --report camera-480p.txt
target/release/playport --synthetic nv12 --seconds 20 --report nv12.txt
target/release/playport --synthetic nv12 --seconds 20 --hide-controls --report nv12-sem-barra.txt
```

## Fase 2 — Áudio independente

O ensaio usou a FaceTime HD em NV12 720p30 via upload, com a barra visível, no mesmo Mac M1. A entrada foi o microfone integrado a 48 kHz. As saídas selecionadas foram os alto-falantes integrados e o endpoint virtual Microsoft Teams Audio. A saída do monitor ficou silenciada durante os ensaios. Os callbacks consumiram PCM normalmente e o relatório registra quantos frames foram consumidos.

| Rodada | Duração | Quadros de vídeo submetidos | Chegada → submissão p50 / p95 / p99 (ms) | Maior intervalo entre submissões (ms) |
| --- | ---: | ---: | --- | ---: |
| [Áudio desligado](validation/audio/video-only.txt) | 22 s | 659 | <1,625 / <2,500 / <2,750 | 37,267 |
| [Áudio ativo](validation/audio/audio-steady.txt) | 22 s | 659 | <2,500 / <2,875 / <3,625 | 40,126 |
| [Ativação, troca e recuperação](validation/audio/audio-transitions.txt) | 22 s | 659 | <2,500 / <2,750 / <3,750 | 40,272 |
| [Saída indisponível](validation/audio/audio-unavailable.txt) | 7 s | 209 | <2,500 / <2,750 / <3,625 | 36,519 |

No exercício, o worker ativou o áudio, trocou da saída interna para a virtual, injetou uma falha de desconexão, reabriu a rota, desativou o áudio e voltou a ativá-lo. Cada abertura bem-sucedida criou uma geração de áudio com fila própria. Os marcadores `video_at_audio_event_since_open_s` registram o contador de submissões de vídeo nos eventos da janela. Os contadores de mídia no relatório são independentes da hora estimada de reprodução do áudio.

As três rodadas de 22 s submeteram 659 quadros cada. Na rodada contínua de áudio, os dois buffers reportados foram de 512 frames e o limite do ring foi de 2.048 frames, cerca de 42,667 ms. A rodada teve zero underruns e overflows no ring e dois xruns reportados pelo backend. O exercício registrou um overflow no ring. O teste com saída indisponível encerrou com vídeo em execução e zero gerações de áudio abertas.

A suíte passou com seis testes, incluindo posicionamento dos planos na GPU, recuperação de underrun e descarte após overflow. Rustfmt e Clippy passaram no Mac e as verificações cruzadas passaram para Windows x64 MSVC e macOS Intel.

Em cada geração, o relatório contém o formato, o tamanho de buffer informado pelo backend, o maior bloco observado, o limite e a ocupação do ring em frames e milissegundos, os underruns, os overflows e os xruns notificados. `audio_silence_frames` conta silêncio de espera ou falta de PCM. `audio_muted` indica quando a saída também silenciou os frames que foram consumidos. Os timestamps de captura e reprodução medem cada callback no domínio do respectivo stream.

Os comandos abaixo reproduzem o exercício com os dispositivos desta bancada.

```sh
target/release/playport --list-audio
target/release/playport --capture 0 0 --seconds 22 --report video-only.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-muted --seconds 22 --report audio-steady.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-alternate coreaudio:MSLoopbackDriverDevice_UID --audio-muted --audio-exercise --seconds 22 --report audio-transitions.txt
```

O comportamento após remoção física, a execução WASAPI no Windows e a latência acústica continuam pendentes. A reprodução com saída silenciada valida a movimentação de PCM e a recuperação. A medição acústica requer sinal e captura externos.

## Fase 3 · Clocks e estabilidade

O monitor estima o drift da entrada em relação à saída. Um valor positivo em `audio_drift_ppm` indica que a entrada avança mais depressa, em relação à sua taxa nominal. O filtro sinc corrige a proporção de consumo de PCM enquanto o vídeo segue sua própria cadência. O relatório identifica o caminho adaptativo ou bypass, as taxas nativas, o último timestamp de mídia de cada stream no relógio do host e a meia largura do intervalo usado para ancorar cada leitura. O timestamp de saída fornecido pelo CPAL representa a hora prevista de reprodução. As duas posições publicadas podem se referir a callbacks diferentes. [Decisões de áudio](architecture/decisions.md) · [Timestamp de saída do CPAL](https://docs.rs/cpal/0.18.2/cpal/struct.OutputStreamTimestamp.html)

O teste determinístico executa duas sessões simuladas de 60 minutos, com taxas nativas de 48 e 44,1 kHz, relógios independentes e jitter em timestamps e ocupação. Para um alvo de 512 frames, a fila modelada permaneceu entre os limites de teste de 375 e 655 frames. Outros testes injetam uma descontinuidade e verificam a retomada das estimativas, convertem um tom por callbacks de tamanhos diferentes e verificam que um xrun elimina o histórico do filtro.

Os ensaios locais usaram a FaceTime HD em NV12 a 720p30 com upload, microfone integrado de 48 kHz, saída interna de 48 kHz e Steam Streaming Speakers de 44,1 kHz. A saída permaneceu silenciada enquanto o PCM passava pelo resampler. Na rodada de transições, houve quatro gerações, troca real de saída virtual e desconexão simulada, com 748 quadros submetidos em 25,154 s. Houve um xrun no backend na primeira geração e seis rejeições de blocos por overflow nas três gerações que abriram a saída virtual. O contador de submissões continuou a avançar durante toda a sequência. [Relatório de transições](validation/clock/transitions.txt)

Na rodada contínua de 180,107 s, a rota de 48 → 44,1 kHz submeteu 5.402 quadros de vídeo, com 29,99 fps e p95 de chegada até submissão inferior a 2,875 ms. A ocupação da fila após saída foi de 1.218, 1.057, 1.018 e 923 frames nas leituras de 0, 60, 120 e 180 s. O pico foi de 1.939 frames, dentro do limite de 2.232. Foram registrados dois overflows, com 1.024 frames descartados, zero underruns, zero xruns e zero descontinuidades de timestamp. O drift estimado no encerramento foi de −28,463 ppm. O RSS medido a cada cinco segundos ficou entre 54,7 e 204,0 MiB, com queda ao longo da rodada. [Relatório contínuo](validation/clock/mixed-rate.txt) · [Amostras de recursos](validation/clock/mixed-rate-resources.txt)

Uma rodada de diagnóstico posterior localizou o último overflow no último bloco de entrada, durante a destruição dos streams. Depois desse teste, o worker passou a sinalizar o encerramento da geração aos callbacks antes de destruir qualquer stream. [Diagnóstico antes do ajuste](validation/clock/mixed-rate-verification.txt)

No reteste das quatro gerações, o áudio registrou zero underruns, overflows e xruns. A câmera entregou 903 amostras e 636 chegaram à submissão. A mailbox de vídeo substituiu 266 amostras, e o maior intervalo entre submissões foi de 1,647 s. Outra execução contínua de 65 s terminou com drift de −29,176 ppm, zero underruns, overflows e xruns e um intervalo de 13,585 s entre submissões de vídeo. [Reteste das transições](validation/clock/transitions-final.txt) · [Reteste contínuo](validation/clock/mixed-rate-final.txt)

O teste de bypass com 30 ms acrescentou 1.440 frames à reserva de entrada de 48 kHz, submeteu 659 quadros em 22,029 s e registrou um xrun de backend, com zero underruns e overflows. [Bypass com atraso](validation/clock/bypass-delay.txt)

Após instrumentar a oclusão da janela, duas execuções de 22 s submeteram 660 quadros cada e registraram zero segundos de oclusão. O p95 de chegada até submissão foi inferior a 2,625 ms com áudio desativado e inferior a 2,750 ms com a conversão de 48 → 44,1 kHz ativa. Os intervalos máximos foram 52,932 e 51,698 ms, respectivamente. A rodada com áudio registrou zero underruns, overflows e xruns. A causa dos intervalos de apresentação nas rodadas anteriores permanece sem confirmação. [Rodada sem áudio](validation/clock/window-audio-off.txt) · [Rodada com áudio](validation/clock/window-audio-on.txt)

Os dez testes automatizados passaram, incluindo os testes de GPU Metal. Clippy passou no Mac Apple Silicon e no alvo cruzado Windows x64 MSVC. A checagem cruzada para macOS Intel também passou.

Para calibrar o atraso por combinação de dispositivos, faça o ensaio de flash e clique descrito na matriz. Meça quando os dois sinais deixam a tela e a saída do monitoramento, calcule quanto o áudio se adianta e aplique esse valor positivo com `--audio-delay-ms`. Repita o ensaio com o ajuste e compare o offset no início e no fim da sessão. [Protocolo de medição](compatibility.md)

```sh
cargo test --locked -- --include-ignored
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:SteamStreamingSpeakers_UID --audio-muted --seconds 180 --report mixed-rate.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-delay-ms 30 --audio-bypass --audio-muted --seconds 22 --report bypass-delay.txt
```

## Fase 4 · MJPEG e fidelidade SDR

O teste em Metal leu de volta os pixels de NV12, YUY2 e UYVY com matrizes BT.601 e BT.709 e faixas limitada e completa. Conferiu preto, branco, vermelho e a ordem dos pixels nos layouts empacotados. O teste separado de decodificação JPEG conferiu as oito barras SDR, com tolerância de três códigos por canal no centro das barras, e exercitou cabeçalho truncado e dimensões divergentes. A saída decodificada também foi conferida em texturas de renderização RGBA8 lineares e sRGB. Os 11 testes passaram. Clippy passou no Mac Apple Silicon e no alvo Windows x64 MSVC, e a checagem cruzada passou para macOS Intel.

As rodadas de oito segundos usaram Metal e upload no Mac M1, com a barra de controles visível. As quatro fontes sintéticas estavam configuradas para 720p60. O MJPEG repetiu um quadro de barras estático, gerado para o ensaio. O valor de p95 mede até a submissão GPU.

| Fonte | Recebidos | Submetidos | FPS submetidos | p95 chegada → submissão |
| --- | ---: | ---: | ---: | ---: |
| [NV12 sintético](validation/formats/synthetic-nv12.txt) | 482 | 474 | 59,10 | <5,000 ms |
| [YUY2 sintético](validation/formats/synthetic-yuy2.txt) | 481 | 477 | 59,48 | <4,625 ms |
| [UYVY sintético](validation/formats/synthetic-uyvy.txt) | 481 | 477 | 59,54 | <16,500 ms |
| [MJPEG sintético](validation/formats/synthetic-mjpeg.txt) | 481 | 477 | 59,55 | <6,375 ms |
| [FaceTime NV12 720p30](validation/formats/facetime-nv12.txt) | 242 | 238 | 29,71 | <2,125 ms |

O decodificador processou 481 imagens MJPEG, com zero falhas e p95 inferior a 3,750 ms. O p95 de UYVY ficou próximo de um período da fonte nesta rodada. A causa segue em aberto e a comparação entre formatos requer rodadas repetidas. O tempo de decodificação MJPEG depende da resolução, do conteúdo e da codificação emitida pela placa.

```sh
cargo test --locked -- --include-ignored
cargo run --release --locked -- --synthetic mjpeg --seconds 8 --report synthetic-mjpeg.txt
```

Ainda faltam capturas físicas MJPEG em AVFoundation e Media Foundation e testes de orientações, chroma siting e cores na cadeia HDMI. A câmera FaceTime desta bancada oferece apenas NV12.

### Prévia experimental P010 SDR

O caminho P010 foi exercitado em 720p60 sintético com barras e rampa de luma, em sessões de 10 segundos no Apple M1 com Metal. As duas rodadas receberam 601 quadros, com zero inválidos. A janela reportou a configuração efetiva da superfície em ambas as execuções.

| Superfície | Quadros submetidos | FPS submetidos | p95 chegada → submissão |
| --- | ---: | ---: | ---: |
| [BGRA8 SDR](validation/formats/p010-sdr8.txt) | 594 | 59,29 | <16,375 ms |
| [RGB10A2 sRGB](validation/formats/p010-sdr10.txt) | 598 | 59,72 | <14,500 ms |

O teste numérico leu de volta uma textura RGB10A2 em Metal e comparou preto, branco, luma e chroma com os valores calculados em CPU para faixa completa e limitada. O teste distinguiu códigos de luma consecutivos com os mesmos oito bits mais altos. A execução da janela confirma o formato entregue ao compositor. A profundidade efetiva no painel continua pendente de medição. A suíte passou com 13 testes, Clippy passou para Apple Silicon e Windows x64 MSVC e a checagem cruzada passou para macOS Intel.

```sh
target/release/playport --synthetic p010 --seconds 10 --report p010-sdr8.txt
target/release/playport --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010-sdr10.txt
```

A captura P010 aguarda uma fonte física em ambos os sistemas. A prévia de captura experimental aceita metadados explícitos de SDR.

### Padrão sintético HDR PQ

O padrão de 720p60 produz P010 limitado com matriz BT.2020 NCL e transferência ST 2084. O teste em CPU compara os códigos de entrada para patches neutros de 0, 100, 203 e 1.000 cd/m². O teste em Metal lê os pixels RGB10A2 de volta e verifica os códigos PQ para preto, cinzas e vermelho. Os 15 testes passaram. Clippy passou no Mac Apple Silicon e no alvo Windows x64 MSVC. A checagem para macOS Intel também passou. [Recomendação ITU-R BT.2100](https://www.itu.int/rec/R-REC-BT.2100)

No Mac M1, a janela configurou RGB10A2 em BT.2100 PQ e submeteu 714 dos 722 quadros recebidos em 12,023 s. A execução registrou zero quadros inválidos e p95 de chegada até submissão inferior a 6,750 ms. O sistema informou margem EDR de 2,0 vezes o branco SDR no fim da rodada. A luminância efetiva e a profundidade do sinal no painel continuam sem medição instrumental. [Relatório do ensaio HDR PQ](validation/formats/hdr-pq.txt)

```sh
target/release/playport --synthetic hdr-pq --seconds 12 --report hdr-pq.txt
```

A configuração PQ é verificada no compositor e o teste de pixels é feito em um alvo GPU fora da tela.

### Padrão sintético HDR HLG

O teste em CPU verificou os códigos de entrada HLG para preto, valores abaixo e no ponto de transição da OETF e branco de pico. O teste em Metal comparou os códigos RGB10A2 de amostras neutras e coloridas nas rotas HLG direta e HLG para PQ. A conversão usa a tela de referência BT.2100 de 1.000 cd/m² e gama 1,2. Os 17 testes passaram. Clippy passou em Apple Silicon e no alvo Windows x64 MSVC, e a checagem cruzada passou para macOS Intel. [Recomendação ITU-R BT.2100](https://www.itu.int/rec/R-REC-BT.2100)

Em duas rodadas sintéticas de aproximadamente 10 segundos a 720p60, no Mac M1 e com Metal, cada rota recebeu 602 quadros e registrou zero inválidos.

| Saída | Quadros submetidos | FPS submetidos | p95 chegada → submissão |
| --- | ---: | ---: | ---: |
| [BT.2100 HLG](validation/formats/hdr-hlg.txt) | 593 | 59,18 | <14,000 ms |
| [HLG convertido para BT.2100 PQ](validation/formats/hlg-to-pq.txt) | 597 | 59,57 | <4,750 ms |

```sh
target/release/playport --synthetic hdr-hlg --seconds 10 --report hdr-hlg.txt
target/release/playport --synthetic hdr-hlg --hlg-to-pq --seconds 10 --report hlg-to-pq.txt
```

A seleção direta HLG requer que a superfície anuncie BT.2100 HLG. O backend DX12 da versão de wgpu usada pelo projeto oferece sinalização PQ para RGB10A2.

### Captura experimental P010 HDR

`--capture-hdr pq` e `--capture-hdr hlg` exigem que o tipo da fonte declare P010 de faixa limitada, primárias BT.2020, matriz BT.2020 NCL e a transferência escolhida. A opção `--hlg-to-pq` também funciona para captura HLG. No macOS, as extensões do formato precisam concordar com o sinal confirmado pelos anexos do sample. No Windows, os atributos de cor são lidos dos tipos de mídia nativo e negociado. [Matriz do Media Foundation](https://learn.microsoft.com/windows/win32/api/mfobjects/ne-mfobjects-mfvideotransfermatrix)

Os 19 testes passaram no Mac M1, incluindo descritores Core Media PQ e HLG e os casos de rejeição por transferência ou faixa divergente. Uma execução com `--capture-hdr pq` recusou a câmera FaceTime NV12 antes de submeter quadros. O reteste SDR da mesma câmera submeteu 238 quadros em oito segundos. O reteste sintético HLG convertido para PQ submeteu 478 quadros em oito segundos. Ambos terminaram com zero quadros inválidos. [Diagnóstico de rejeição do modo SDR](validation/formats/hdr-capture-sdr-rejected.txt)

Clippy passou em Apple Silicon e no alvo Windows x64 MSVC, incluindo a compilação do teste que constrói tipos Media Foundation. A checagem cruzada macOS Intel também passou. A execução em Windows, a captura com placa HDMI HDR, os metadados estáticos de masterização e a medição de luminância no painel continuam pendentes.

## Fase 5 · Seleção local e perfis

Na abertura sem argumentos, o aplicativo oferece seleção de câmera, modo SDR e dispositivos de áudio opcionais. O perfil guarda os identificadores estáveis dos dispositivos e uma chave do modo que inclui geometria, FPS racional, layout e metadados. A gravação só ocorre depois da primeira submissão de vídeo. Na próxima abertura, um perfil automático volta à seleção se o dispositivo ou modo salvo tiver desaparecido. O inventário de áudio é entregue separadamente da lista de vídeo.

No Mac M1, o ensaio pela janela selecionou a FaceTime HD em 720p30 NV12, abriu a prévia e gravou um perfil temporário. A primeira execução submeteu 471 quadros. Na execução seguinte, a mesma prévia abriu automaticamente usando o perfil e submeteu 192 quadros. Ambas registraram zero quadros inválidos. O ensaio de captura usou áudio desativado. Os 21 testes passaram, incluindo gravação e substituição do perfil, restauração pelo identificador estável e recusa de um modo salvo cuja taxa mudou de 60 para 59,94 fps. Clippy passou em Apple Silicon e Windows x64 MSVC, e a checagem cruzada passou para macOS Intel.

Ainda faltam homologar a seleção no Windows e exercitar a reconexão física. A seleção da janela cobre SDR. A captura HDR experimental continua disponível por CLI.

### Volume e mute

A barra de controles e a tela de configuração ganharam volume de 0 a 100% e mute. **M** alterna o mute durante a prévia. O teste PCM verificou a mudança de ganho, o silêncio com consumo da fila, a retomada com rampa e a preservação do nível em uma nova geração. Os testes de perfil cobriram os controles novos e a abertura de perfis antigos com 100% e som ativo.

No Mac M1, o ensaio pela janela com vídeo sintético alterou o volume de 35% para 60%, desativou o mute com **M** e voltou a ativá-lo com a caixa **Silenciar**. O relatório confirmou três ajustes e 3.284 quadros de vídeo submetidos. Nesse ensaio, o processo de teste permaneceu em abertura de áudio. [Relatório da janela](validation/audio/volume-controls.txt)

Um ensaio separado via CLI abriu Core Audio com entrada de 48 kHz e saída virtual de 44,1 kHz a 35% com mute. O monitor consumiu 518.144 frames de áudio com mute ativo e submeteu 712 quadros de vídeo. Houve zero underruns e overflows no ring e um xrun informado pelo backend. Passaram os 23 testes e as checagens para Windows x64 MSVC e macOS Intel. [Relatório da rota Core Audio](validation/audio/volume-mute.txt)

### Estado do sinal

O diagnóstico observa os callbacks, os quadros válidos e a repetição do timestamp antes da apresentação. Nos caminhos por upload, amostra também os pixels dos planos. Uma assinatura igual indica imagem sem alterações detectadas e pode corresponder a uma cena estática. IOSurface verifica atividade e timestamps sem ler pixels na CPU. Quando faltam callbacks ou quadros válidos por dois segundos, a prévia fica preta até receber uma imagem válida. Os avisos aparecem na barra da prévia e no título da janela.

O exercício sintético de 17 segundos no Mac M1 detectou imagem repetida em 4,020 s, ausência de sinal em 9,038 s e timestamp repetido em 14,003 s. O vídeo voltou ao estado normal após cada evento. Foram submetidos 833 quadros de vídeo. O áudio Core Audio silenciado consumiu 739.328 frames em uma única geração, com zero underruns e overflows no ring e um xrun informado pelo backend. [Relatório do exercício](validation/signal/exercise.txt)

Os ensaios FaceTime NV12 a 720p30 submeteram 238 quadros por upload e 239 por IOSurface. Ambos registraram zero quadros inválidos e p95 de observação do sinal abaixo de 0,125 ms. Passaram 27 testes, Clippy em Apple Silicon e Windows x64 MSVC e a checagem cruzada para macOS Intel. [FaceTime por upload](validation/signal/facetime-upload.txt) · [FaceTime por IOSurface](validation/signal/facetime-iosurface.txt)

### Troca de dispositivos durante a prévia

A edição de um perfil ativo usa a mesma janela. A captura de vídeo continua enquanto a seleção está aberta, com apresentação retomada ao sair dela. Ao aplicar uma mudança de vídeo, a captura anterior recebe um sinal de parada e a nova geração começa depois que o worker anterior termina. Ao aplicar uma mudança apenas de áudio, a geração de vídeo e seus contadores continuam. Os eventos de configuração e erro das gerações anteriores são descartados.

No Mac M1, a FaceTime HD alternou de NV12 720p30 para 480p30 na mesma janela. A nova geração submeteu 226 quadros sem inválidos e salvou 480p no perfil. Em outro ensaio, a saída de áudio mudou de Steam Streaming Speakers a 44,1 kHz para Microsoft Teams Audio a 48 kHz, com mute a 35% preservado. O vídeo ficou na geração 1 e submeteu 443 quadros. A apresentação da imagem fica suspensa enquanto o seletor está aberto, por isso o total da rodada inclui a pausa de edição. [Troca de modo de vídeo](validation/setup/switch-video.txt) · [Troca de saída de áudio](validation/setup/switch-audio.txt)

Os 28 testes passaram. Clippy passou no Mac M1 e no alvo Windows x64 MSVC. A checagem cruzada para macOS Intel passou. A troca entre duas placas físicas ainda precisa de homologação.

### Reconexão da entrada de vídeo

Quando o backend indica perda da entrada em uma prévia aberta por perfil, o aplicativo limpa a imagem e tenta reabrir o mesmo dispositivo e modo a cada segundo. A recuperação só é registrada na primeira submissão de vídeo. Abrir o seletor pausa as tentativas. Aplicar outra rota de vídeo cancela a espera pela entrada anterior.

No Mac M1, `--synthetic reconnect --seconds 9` simulou a perda da entrada com vídeo ativo. A primeira tentativa encontrou a entrada ainda indisponível. A segunda retomou o vídeo em NV12 720p60 e submeteu 255 quadros sem inválidos. A rota Core Audio manteve uma sessão e consumiu 350.208 frames com mute ativo, sem underruns ou overflows na fila. O backend registrou um xrun. [Relatório de reconexão](validation/setup/reconnect-synthetic.txt)

Os 28 testes passaram. Clippy passou em Apple Silicon e no alvo Windows x64 MSVC, e a checagem cruzada passou para macOS Intel. A remoção e a reinserção de uma placa de captura continuam pendentes nos dois sistemas.

## Fase 6 · Pacote macOS para teste local

O script `packaging/macos/package.sh` gerou `target/dist/PlayPort-macos-universal.zip` com as duas arquiteturas no mesmo `PlayPort.app`. Após extrair o ZIP, passaram a verificação da assinatura ad hoc nas duas arquiteturas, a leitura das descrições de acesso à câmera e ao microfone e a checagem de que as dependências dinâmicas são bibliotecas do macOS. As duas arquiteturas declaram macOS 14.0 como mínimo, em acordo com o `Info.plist`.

No Mac M1 com macOS 26.6.2, o LaunchServices abriu a cópia extraída fora da árvore do projeto. Em duas execuções do diagnóstico sintético de cinco segundos, a versão arm64 submeteu 291 quadros e a versão x86_64 via Rosetta submeteu 293. Ambas registraram zero quadros inválidos. Passaram também os 28 testes do projeto. [Diagnóstico arm64](validation/distribution/macos-arm64.txt) · [Diagnóstico x86_64](validation/distribution/macos-x86_64.txt)

Faltam testar os pedidos de permissão da cópia empacotada e executar em um Mac Intel e no macOS 14. A assinatura Developer ID e a notarização para distribuição pública seguem pendentes. [Distribuição no macOS](https://developer.apple.com/macos/distribution/)

## Fase 6 · Pacote Windows x64 e CI

O script `packaging/windows/package.py` prepara o ZIP portátil com `PlayPort.exe`. A compilação padrão usa MSVC. O workflow em `.github/workflows/packages.yml` define builds nativos e publicação dos ZIPs como artefatos da execução. No job Windows, o `--help` da cópia extraída verifica a inicialização do executável. O workflow passou na análise do `actionlint`. A execução no GitHub Actions permanece pendente.

No Mac M1, o build release de `x86_64-pc-windows-gnullvm` com LLVM-MinGW 20261202 gerou `target/dist/PlayPort-windows-x64-gnullvm.zip`. O ZIP passou na verificação de integridade e o executável extraído corresponde à saída da compilação. A inspeção confirmou PE32+ AMD64, ausência de assinatura, importações de Media Foundation, DXGI e MMDevice e ausência de dependência dinâmica dos runtimes MinGW. [LLVM-MinGW](https://github.com/mstorsjo/llvm-mingw/releases/tag/20261202)

No mesmo Mac, passaram os 28 testes locais e o Clippy para o alvo Windows x64 MSVC. Ainda faltam a compilação release MSVC no runner, a execução do pacote em Windows 11 com D3D12, WASAPI e uma placa HDMI, e a assinatura para distribuição pública.

## Critérios em aberto

A Fase 1 continua aberta para execução Windows com Media Foundation e D3D12, comparação com DirectShow e D3D11, capturas HDMI em ambos os sistemas e medição externa com o protocolo da matriz. A compatibilidade e a cadência da importação IOSurface em placas HDMI ainda precisam de validação. O protótipo de áudio foi exercitado em paralelo com essa pendência. [Matriz e protocolo](compatibility.md)

A homologação da Fase 3 exige sessões físicas de pelo menos 60 minutos na matriz inicial e comparação do offset audiovisual com uma referência óptica e acústica. A bancada desta rodada dispõe de áudio integrado, saídas virtuais e câmera FaceTime. A execução WASAPI, a remoção física e a cadeia HDMI com áudio embutido ainda precisam das respectivas bancadas.
