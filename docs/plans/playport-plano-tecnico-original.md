# Plano técnico — player de captura em Rust para Windows e macOS

Referência: 3 de dezembro de 2026. Nome do produto a definir.

Este documento é um plano de implementação baseado em leitura de código e documentação oficial. Os aplicativos não foram executados com placas físicas nesta análise; não há resultados de benchmark. Os números apresentados como metas são propostas de engenharia, não desempenho já demonstrado.

## 1. Objetivo e contrato do produto

Construir um aplicativo desktop em Rust para selecionar uma placa de captura, selecionar uma entrada e uma saída de áudio e jogar em uma janela ou em tela cheia. O programa deve lembrar a configuração e reconectar os dispositivos nas próximas aberturas.

Prioridades:

1. Preservar a informação que a placa efetivamente entrega, dentro dos modos explicitamente suportados pelo aplicativo e pela tela.
2. Minimizar a latência acrescentada pelo aplicativo e impedir que ela cresça ao longo da sessão.
3. Manter vídeo e áudio independentes quanto a processamento, filas, agendamento e recuperação de falhas.
4. Entregar experiência simples de abrir e jogar em Windows e macOS.

O modo padrão deve apresentar vídeo sem esperar áudio. Capturar sem áudio, iniciar áudio posteriormente, trocar a saída ou perder um dispositivo exclusivamente de áudio não deve parar a imagem. Essa independência vale para operações e falhas exclusivas do áudio; remover a placa física compartilhada ou uma restrição do driver pode afetar ambos os caminhos. Nesses casos, registrar a causa e recuperar a sessão, sem introduzir dependência adicional no aplicativo.

### Como interpretar “sem delay”

A especificação implementável é **menor latência prática, medida, sem espera deliberada do vídeo pelo áudio no modo padrão**. A cadeia inclui fonte, placa, transporte, driver, decodificação eventualmente necessária, aplicativo, GPU, compositor e tela. O aplicativo controla apenas parte dela.

Registrar separadamente:

- Latência dentro do aplicativo: chegada do sample, processamento, submissão GPU e apresentação observável.
- Latência externa de vídeo: evento na fonte até imagem visível.
- Latência externa de áudio: evento sonoro na fonte até saída audível.
- Diferença audiovisual e sua evolução durante a sessão.

Um intervalo de 60 fps equivale a aproximadamente 16,67 ms; 120 fps, 8,33 ms. Esses valores são apenas a divisão de um segundo pela taxa de quadros, e não estimativas da latência total de uma placa.

### Como interpretar “fidelidade total”

Preservar resolução, cadência, profundidade, informação de cor e canais recebidos; realizar as conversões necessárias para a tela e a saída de áudio de maneira correta e explícita. O aplicativo não recupera informação já perdida pela fonte ou pela placa. Conversão YUV/RGB, gestão de cor e correção de clocks podem ser necessárias; fidelidade não significa proibir toda transformação.

O programa deve distinguir **modo solicitado**, **modo negociado** e **dados realmente recebidos**. Uma mudança de 4:2:2 para 4:2:0, de 10 para 8 bits ou de resolução/FPS não pode ocorrer silenciosamente.

## 2. Repositórios analisados e conclusões

Revisões inspecionadas:

| Projeto | Branch observada | Commit |
|---|---|---|
| OBS Studio | master | `d6101e1a8a38447f10eddc434c30f347ea827452` |
| Veyra-NRVideo | main | `fd534f435cb98718eec1d75dd9204628443c74b6` |
| libdshowcapture, dependência examinada do OBS | submódulo do OBS | `8878638324393815512f802640b0d5ce940161f1` |

Os links de código ao final fixam essas revisões. O agente implementador deve registrar novamente os SHAs caso estude versões posteriores.

### 2.1 OBS: separação de áudio e vídeo já existe

`win-dshow.cpp` tem callbacks próprios para áudio e vídeo e permite configurar buffering. No macOS, `OBSAVCapture.m` cria filas separadas para os dois tipos de sample. A documentação de fontes assíncronas descreve sincronização do áudio ao vídeo por timestamps. Portanto, a separação proposta deve ser acompanhada por uma política de apresentação e de filas mais adequada ao uso para jogar. [O1], [O2], [O3]

No caminho assíncrono sem buffering, `ready_async_frame` usa o frame mais recente. O loop gráfico ainda tem sua cadência de renderização. Estudar ambos é necessário para localizar espera entre chegada e exibição. [O4], [O5]

Na monitoração Windows, `process_audio_delay` considera o timestamp do último vídeo e o padding da saída. No macOS, o código de monitoração usa três buffers AudioQueue: a fórmula corresponde a cerca de 30 ms por buffer e limiar inicial/de recuperação de 90 ms. Isso é uma leitura da política de buffering, não uma medição da latência total do OBS. [O6], [O7]

O caminho Windows de decode por hardware também pode transferir o resultado para memória CPU. Logo, habilitar hardware decode não prova um caminho sem cópias. [O8]

**Aplicação ao projeto:** estudar compatibilidade e timestamps do OBS; criar e medir um caminho dedicado de exibição e reprodução de áudio. Embutir libobs não é a arquitetura proposta inicialmente.

### 2.2 Veyra: referência próxima, com escolhas a avaliar

O aplicativo principal examinado usa C++20, Qt/QML e Direct3D 12 no Windows. O caminho não Windows no CMake se refere a um módulo OBS separado; não demonstra um player macOS equivalente. [V1]

`CaptureCardSource.cpp` usa captura DirectShow e mantém um frame pendente, substituindo conteúdo antigo. Há buffers adicionais de staging e de consumo; a capacidade lógica da fila não é a quantidade total de buffers. O caminho de upload otimizado faz uma cópia do driver para memória de upload mapeada, com fallback quando necessário. [V2], [V3]

`WasapiAudioInput` tem worker próprio e recuperação independente. `CaptureAudioSession` mantém fila, resampling e sincronização do áudio com observações de vídeo apresentado. Os limites de atraso automático de 1500 ms e de fila de 2000 ms são tetos defensivos, não latências normais medidas. [V4], [V5]

Há compromissos de fidelidade: o ranking de formatos prioriza custo; `planarToNv12` pode reduzir MJPEG 4:2:2 para 4:2:0; o fallback de `convertToNv12` pode reduzir profundidade para 8 bits. Esses caminhos não devem ser reproduzidos como padrão de preservação máxima. [V6], [V7]

Também existe `LiveCapturePacer`: em condições de jitter, pode segurar um frame por até o menor valor entre 8 ms e meio período. O agente deve avaliar essa troca entre cadência e latência. [V8]

**Aplicação ao projeto:** estudar negociação, mailbox, ownership, recuperação e métricas; definir política própria de fidelidade, filas e apresentação.

## 3. Etapa obrigatória para o agente: estudar a implementação

Esta etapa faz parte do trabalho, mesmo com a análise inicial deste documento.

### Procedimento

1. Obter os dois repositórios indicados pelo usuário e as dependências diretamente relevantes.
2. Fixar revisões e registrar SHA, versão, plataforma e configuração de build.
3. Ler os arquivos e símbolos abaixo, seguindo as chamadas até os pontos de captura, processamento e saída.
4. Desenhar os caminhos de dados e registrar cada fila, buffer, cópia, conversão, thread e fonte de tempo.
5. Distinguir conclusões de leitura, hipóteses e resultados medidos.
6. Propor decisões para o novo aplicativo com justificativa e teste de validação.
7. Prosseguir para as provas de conceito após documentar as decisões; escolhas técnicas rotineiras não dependem de uma rodada extra de autorização.

### Roteiro mínimo de leitura

| Projeto e arquivo | Símbolos ou assunto |
|---|---|
| OBS: `plugins/win-dshow/win-dshow.cpp` | `OnVideoData`, `OnAudioData`, `SetupBuffering`, negociação de vídeo/áudio |
| OBS: `deps/libdshowcapture/src/source/capture-filter.cpp` e `device.cpp` | `CapturePin::Receive`, timestamps, allocator, sugestões de buffering |
| OBS: `plugins/win-dshow/ffmpeg-decode.c` | Decode e transferências entre GPU e CPU |
| OBS: `libobs/obs-source.c` | `cache_video`, `ready_async_frame`, `obs_source_update_async_video`, ajuste temporal |
| OBS: `libobs/obs-video.c` | `obs_graphics_thread_loop`, cadência e apresentação |
| OBS: `plugins/win-wasapi/win-wasapi.cpp` | `ProcessCaptureData`, relógios, eventos e reconexão |
| OBS: `libobs/audio-monitoring/win32/wasapi-output.c` | `process_audio_delay`, padding, inicialização de saída |
| OBS: `plugins/mac-avcapture/OBSAVCapture.m` e `plugin-main.m` | Filas, CMSampleBuffer, CVPixelBuffer, IOSurface e fast path |
| OBS: `libobs/audio-monitoring/osx/coreaudio-output.c` | AudioQueue, buffers e pré-preenchimento |
| Veyra: `src/source/CaptureCardSource.cpp` | `SampleCB`, configuração, mailbox, descarte, `tryRead` |
| Veyra: `src/source/WasapiAudioInput.cpp` | Worker de captura, eventos, timestamps e recuperação |
| Veyra: `src/sink/CaptureAudioSession.cpp` e `WasapiAudioSink.cpp` | Fila PCM, clock, resampling, offset e saída |
| Veyra: `include/veyra/sink/CaptureSyncTarget.h` | Estimativa de sincronização e limites da medição |
| Veyra: `include/veyra/pipeline/CaptureUploadFrame.h` | Cópias, upload, fences e vida útil |
| Veyra: `CaptureFormatRank.h`, `CaptureFormatSelection.h`, `CaptureMediaType.h` em `include/veyra/source` | Negociação e metadados de cor |
| Veyra: `src/source/CaptureCompressedDecoder.cpp` | Preservação de chroma e profundidade no decode |
| Veyra: `include/veyra/engine/LivePresentationTiming.h`, `src/engine/VideoPresenter.cpp`, `src/gfx/PresentSink.cpp` | Pacing, VSync, modo de apresentação e saída de cor |

### Entregáveis da pesquisa

- `docs/research/obs.md`: mapa de implementação e achados referenciados.
- `docs/research/veyra.md`: mesmo formato, incluindo compromissos de qualidade.
- `docs/research/comparison.md`: decisão de adotar, adaptar ou excluir cada mecanismo.
- `docs/architecture/decisions.md`: backends candidatos, critérios e escolhas após os protótipos.
- `docs/compatibility.md`: hardware disponível, versões mínimas propostas e cobertura real.

Cada achado deve ter: repositório, SHA, arquivo, símbolo, comportamento observado, consequência e validação pendente. Analisar também os avisos de licença por componente antes de incorporar código ou dependências. O OBS anuncia GPLv2 ou posterior, e o Veyra apresenta GPLv3; arquivos e dependências podem ter termos próprios. [L1], [L2]

## 4. Arquitetura recomendada

### Dois caminhos independentes com observação temporal comum

```mermaid
flowchart TB
    V["Entrada de vídeo"] --> VC["Captura e decode necessário"]
    VC --> M["Frame mais recente"]
    M --> R["Conversão de cor e GPU"]
    R --> T["Tela"]
    A["Entrada de áudio"] --> AC["Captura de PCM"]
    AC --> B["Buffer limitado"]
    B --> C["Correção gradual de clock"]
    C --> S["Saída de áudio"]
    O["Relógios, timestamps e métricas"] -.-> M
    O -.-> C
```

Separação significa independência de processamento e agendamento. O mesmo dispositivo pode fornecer áudio e vídeo por uma sessão nativa com callbacks separados. Não exigir duas aberturas simultâneas do hardware quando a API não as comportar.

### 4.1 Vídeo

- Capturar no formato explicitamente negociado e validar os samples recebidos.
- Manter o callback curto: timestamp, retenção ou cópia necessária, publicação e retorno.
- Usar uma mailbox com no máximo um frame pronto pendente de consumo.
- Ao chegar um frame novo, substituir o pendente antigo, liberando recursos com segurança.
- Selecionar o frame mais recente perto da oportunidade real de renderização.
- Limitar trabalho em voo e backlog de apresentação, além da fila do aplicativo.
- Reutilizar buffers e texturas; contar cópias CPU, uploads e transferências GPU/CPU.
- Nunca aguardar inicialização, erro, buffer ou recuperação do áudio para apresentar vídeo.

A mailbox principal deve ficar **depois da decodificação**, quando há frames completos. Pacotes H.264/HEVC podem depender de pacotes anteriores: a fila comprimida precisa de política própria, limites e recuperação em keyframe. MJPEG permite avaliar descarte por imagem independente. Não aplicar descarte indiscriminado de pacotes a todos os codecs.

Uma fila lógica de um frame não exige um único buffer físico. Captura, decode e GPU podem usar recursos simultaneamente. Implementar pool limitado, referências com ownership claro e liberação após conclusão da GPU; reter samples do driver excessivamente também pode bloquear a captura.

### 4.2 Áudio

- Escolher entrada e saída independentemente, usando identificadores persistentes.
- Capturar e reproduzir por eventos/callbacks próprios.
- Usar ring buffer pré-alocado, com capacidade e ocupação medidas em frames de áudio e milissegundos.
- Definir o relógio da saída como referência de consumo.
- Estimar a diferença gradual entre ritmos de entrada e saída e corrigir com resampling adaptativo de boa qualidade quando necessário.
- Evitar alocação, I/O de disco, logs síncronos, locks prolongados e trabalho de interface no callback de áudio.
- Tratar underrun com silêncio controlado e recuperação; tratar overflow com política explícita de retorno ao tempo real.
- Reinicializar estimadores e filas quando houver descontinuidade ou troca de dispositivo.

Separar três mecanismos: **jitter** é a irregularidade de chegada; **drift** é a diferença persistente de ritmo entre relógios; **offset A/V** é o desalinhamento entre o conteúdo sonoro e visual apresentado. O controlador não deve reagir a toda rajada como se fosse drift. Usar timestamps e tendência filtrada, limitando velocidade e amplitude da correção.

Áudio bit-perfect contínuo não deve ser prometido para qualquer par de dispositivos independentes junto com correção de drift. Oferecer bypass de processamento quando as condições forem demonstradas; expor no diagnóstico quando há conversão de taxa, canais, ganho ou correção temporal.

### 4.3 Sincronização audiovisual

Guardar timestamp do dispositivo e timestamp monotônico de chegada separadamente. Mapear domínios de clock antes de compará-los; um timestamp relativo a uma sessão não é automaticamente comparável ao de outro dispositivo.

No modo padrão de jogo:

- O vídeo segue imediatamente para a próxima apresentação possível.
- O áudio busca o menor buffer estável e pode receber correção de drift.
- Se o áudio estiver adiantado, um atraso de áudio explícito pode alinhá-lo ao vídeo.
- Se o áudio chegar atrasado, reduzir a cadeia de áudio é a primeira medida. Um offset negativo não cria samples ainda não recebidos.

Sincronização estrita que acrescente atraso de vídeo pode existir posteriormente como opção explícita. Ela deve mostrar o custo e permanecer desligada no perfil de menor latência visual. O início do vídeo nunca deve depender de terminar uma calibração de áudio.

### 4.4 Controle, threads e vida útil

Separar plano de controle — seleção, configuração, UI e reconexão — do plano de mídia. Chamadas de dispositivo potencialmente bloqueantes ficam em workers apropriados. O agendador geral de tarefas assíncronas não deve ditar a execução dos callbacks de tempo real.

Cada pipeline mantém sua própria geração. Trocas ou reconexões exclusivamente de áudio invalidam apenas callbacks e recursos de áudio. Operações que reinicializem um dispositivo ou uma sessão nativa compartilhada coordenam a renovação das duas gerações. Callbacks antigos devem ser ignorados. Buffers antigos só podem ser liberados quando seus consumidores e a GPU concluírem o uso. Áudio e vídeo devem ter estados de recuperação independentes.

## 5. Stack e backends por sistema

### Recomendação geral

Core em Rust, captura e áudio nativos e renderização escolhida após uma prova curta com a janela final. D3D11/DXGI no Windows e Metal no macOS são as implementações de referência para comparar interoperabilidade. `wgpu` é candidato para renderização compartilhada, sujeito a comprovar formatos, transferência, cor e apresentação.

| Área | Windows | macOS |
|---|---|---|
| Captura inicial | Media Foundation, Source Reader assíncrono | AVFoundation, VideoDataOutput |
| Compatibilidade | Comparar DirectShow nos dispositivos-alvo | Enumerar formatos e APIs efetivamente disponíveis |
| Render de referência | D3D11/DXGI | Metal/CoreVideo |
| Áudio | WASAPI orientado a eventos | Core Audio/HAL/Audio Unit |
| Bindings Rust | Família `windows` | Família `objc2` e bindings de Core Audio/CoreVideo |
| Interface candidata | `winit` e UI leve, como `egui` | Mesma camada quando a integração cumprir os critérios |

Fixar versões e testar suas implementações. Versões mínimas de sistema e arquiteturas entram na matriz de compatibilidade; suporte a uma plataforma não comprova automaticamente suporte a todas as suas arquiteturas.

### 5.1 Windows

O Source Reader assíncrono retorna dados por `OnReadSample`; a chamada síncrona padrão pode bloquear. Avaliar `MF_LOW_LATENCY` e evitar transformações automáticas desnecessárias, sempre verificando o resultado efetivo. Comparar Media Foundation e DirectShow por dispositivo, formato, fidelidade e latência. [P1], [P2]

`MF_SOURCE_READER_D3D_MANAGER` ajuda decodificadores compatíveis a usar buffers D3D; isso não garante que toda placa forneça texturas GPU. Confirmar o tipo real de sample, quantidade de cópias e sincronização. [P3]

Para áudio, começar com WASAPI compartilhado por eventos, consultando períodos válidos via `IAudioClient3` quando suportado. Testar o menor período estável aceito. A disponibilidade depende do dispositivo e do driver. Modo exclusivo é uma opção a comparar, não um requisito universal. [P4], [P5]

Na apresentação, consultar capacidades, limitar o número de frames em voo e evitar acumular trabalho. Medir VSync e modos de menor espera com os respectivos efeitos visuais. O padrão do produto deve conciliar imagem íntegra e baixa latência; tearing pode ser uma opção avançada claramente descrita.

### 5.2 macOS

Usar AVFoundation com fila de vídeo dedicada e `alwaysDiscardsLateVideoFrames = true`. Apple documenta que essa política limita a fila final e evita acúmulo de frames atrasados. Ainda é necessário dimensionar o processamento e registrar descartes. [P6]

Selecionar formatos de saída a partir da placa e do formato ativo; não solicitar BGRA indiscriminadamente quando isso acrescentar conversão. Preservar anexos de cor e a precisão temporal do CMSampleBuffer. [P7]

Explorar `CVMetalTextureCache` para mapear planos de CVPixelBuffer para texturas Metal. Manter referências vivas até a conclusão dos comandos GPU; wrappers Rust precisam tornar essa regra explícita. [P8]

Para áudio, implementar entrada/saída Core Audio/HAL ou adotar uma biblioteca que exponha os controles e timestamps necessários. Incluir permissões de câmera/microfone, mudança de saída, suspensão e reconexão no protótipo.

### 5.3 Escolha de bibliotecas e interface

`cpal` pode ser avaliada como camada de áudio, comparando a versão fixada com WASAPI/Core Audio direto. Confirmar tamanho efetivo de buffer, clocks, recuperação e configuração disponíveis; não concluir limitações ou garantias a partir de versões antigas. [P11]

`wgpu` oferece integração de recursos nativos que exige tratamento por backend e regras de segurança/ownership. D3D11 para um renderizador DX12 precisa de interoperabilidade demonstrada. A configuração atual de superfície inclui espaço de cor, mas formatos e modos de apresentação dependem de capacidades; `desired_maximum_frame_latency` é uma indicação ao backend. [P9], [P10]

O protótipo de UI deve desenhar **vídeo e controles na janela pretendida**, medindo se a integração cria outra composição, cópias ou esperas. Só fechar a combinação `winit`/`egui`/renderizador depois desse teste. Se o caminho comum não cumprir o orçamento, manter o core compartilhado e usar apresentadores nativos. Evitar transportar cada frame pelo estado da UI ou por serialização.

## 6. Requisitos de fidelidade

### Vídeo

Registrar e preservar:

- Resolução e FPS racional, incluindo a distinção 60 e 60000/1001.
- Formato recebido: NV12, YUY2/UYVY, RGB/BGRA, P010 e outros suportados.
- Profundidade e subamostragem de chroma.
- Range limitado/completo, matriz, primárias, transferência e chroma siting.
- Strides, organização dos planos, orientação, proporção e modo progressivo/entrelaçado.

A seleção automática deve considerar qualidade e capacidade real, sem tratar “mais barato de processar” como “mais fiel”. Se duas opções tiverem compromissos diferentes, expor a decisão no perfil avançado. Confirmar o formato efetivo após abrir a captura e em cada mudança.

Renderizar por shader com conversão de cor validada. Evitar uma redução intermediária desnecessária de 10 para 8 bits ou de 4:2:2 para 4:2:0. Oferecer visualização 1:1 em pixels físicos e ajuste à janela com proporção preservada. Declarar o método de escala; deixar filtros artísticos, nitidez artificial, super-resolução e geração de frames fora do caminho padrão.

Quando metadados estiverem ausentes, mostrar “inferido/desconhecido” no diagnóstico e permitir override por dispositivo. Não apresentar inferência como informação confirmada.

### SDR, 10 bits e HDR

Começar a validação com SDR para isolar problemas. A arquitetura deve transportar profundidade e metadados desde o início. P010, por si só, não define HDR.

Antes de anunciar suporte a um modo 10-bit/HDR, validar captura, decode, processamento, precisão de texturas, transferência, espaço de cor da superfície e capacidade da tela. HDR para tela SDR exige uma transformação explícita; não pode ser anunciado como preservação HDR. Um modo ainda não implementado deve aparecer como não suportado, ou oferecer conversão identificada, sem degradação silenciosa.

### Áudio

Preservar canais e sample rate quando viável; negociar a saída e registrar toda conversão necessária. Não fixar 48 kHz como regra universal apenas porque um projeto de referência faz isso. Volume, mute e rampas para evitar estalos são funções próprias; AGC, denoise, equalização e efeitos ficam desligados por padrão.

Descarte de frames sob sobrecarga preserva a resposta temporal, mas reduz a fidelidade de movimento. O objetivo para um modo suportado é estabilidade sem perdas sustentadas. Se a máquina não acompanhar, indicar a limitação em vez de reduzir resolução ou FPS automaticamente.

## 7. Organização sugerida do código

Os itens abaixo podem começar como módulos e virar crates quando houver uma fronteira útil. Não criar abstrações extensas antes dos protótipos.

| Módulo | Responsabilidade |
|---|---|
| `core` | Sessão, geração, eventos, capacidades e configuração |
| `media-types` | VideoFrame, AudioPacket, timebases, metadados e propriedade dos buffers |
| `capture-windows` / `capture-macos` | Enumeração, negociação, callbacks e reconexão |
| `audio-windows` / `audio-macos` | Entrada, saída, clocks e eventos nativos |
| `video-presenter` | Mailbox, importação/upload, conversão e apresentação |
| `audio-engine` | Ring buffer, drift, resampling e política de recuperação |
| `app` | Seleção de dispositivos, fullscreen, perfis e controles |
| `diagnostics` | Métricas, traces e exportação local de relatórios |

`VideoFrame` deve carregar sequência, geração, timestamp de origem com domínio/timebase, chegada monotônica, geometria, cor e handle de CPU ou GPU. `AudioPacket` precisa de posição de sample, timestamps, formato/canais, descontinuidades e geração. Não obrigar todo frame a virar `Vec<u8>`; não presumir que todo handle nativo pode circular por qualquer thread.

## 8. Fases e critérios de conclusão

### Fase 0 — Pesquisa, hardware e decisões

Produzir os relatórios da seção 3; identificar placas e saídas de áudio disponíveis, versões dos sistemas, GPUs, monitores e modos de captura. Definir a primeira matriz suportada e o método de benchmark.

**Concluída quando:** os caminhos dos projetos estão mapeados, os backends candidatos e seus riscos estão documentados e os testes necessários são reproduzíveis.

### Fase 1 — Vídeo mínimo nos dois sistemas

Criar executável de diagnóstico por plataforma: enumerar dispositivos/modos, abrir captura, validar formato, mostrar imagem sem áudio e registrar timestamps, cópias, filas e drops. Testar a integração de controles na janela final. Comparar os caminhos relevantes Windows e a integração Metal no macOS.

**Concluída quando:** há imagem estável em Windows e macOS, modo efetivo confirmado e relatório de latência por estágio. Sem acesso a hardware, declarar o que foi validado por simulação e qual validação física falta.

### Fase 2 — Áudio independente

Adicionar seleção de entrada e saída, ring buffer, callbacks nativos e recuperação isolada. Rodar vídeo com áudio desligado, ligado, desconectado e sendo reconfigurado.

**Concluída quando:** operações de áudio não interrompem vídeo e a comparação p50/p95/p99 não mostra regressão sem explicação. Buffer e ocupação efetivos ficam visíveis no diagnóstico.

### Fase 3 — Clocks e estabilidade

Implementar mapeamento de timestamps, estimação filtrada de drift, resampling adaptativo, detecção de descontinuidades e calibração de offset. Executar sessão de pelo menos 60 minutos na matriz inicial.

**Concluída quando:** não há crescimento contínuo das filas, memória ou diferença A/V; underruns, overflows e recuperações são contabilizados e explicáveis.

### Fase 4 — Fidelidade e formatos

Validar SDR, caminhos crus, MJPEG e formatos adicionais necessários às placas-alvo. Testar precisão de cor e profundidade. Implementar 10-bit/HDR antes de anunciar esses modos, com validação ponta a ponta da saída.

**Concluída quando:** todos os modos anunciados preservam as características prometidas e passam nos padrões visuais/numeráveis definidos. Modos não suportados têm comportamento explícito.

### Fase 5 — Experiência de abrir e jogar

Implementar perfis, seleção simples, abertura automática dos últimos dispositivos, tela cheia, proporção, 1:1, volume/mute, atalhos e mensagens de estado. Abrir vídeo assim que possível, com progresso de áudio independente. Tratar ausência de sinal e identificar imagem congelada.

**Concluída quando:** a pessoa consegue configurar uma vez e jogar nas próximas aberturas, inclusive após desconectar e reconectar os dispositivos.

### Fase 6 — Distribuição e homologação

Builds reproduzíveis e CI para os alvos definidos, testes em máquinas físicas, empacotamento Windows e macOS, permissões e assinatura/notarização conforme distribuição. Exportar relatório de diagnóstico sem exigir conta ou rede para jogar.

**Concluída quando:** instalação e uso funcionam fora das máquinas de desenvolvimento e a matriz publicada corresponde ao hardware realmente testado.

As provas Windows e macOS devem começar em paralelo. Só estimar prazo de entrega depois de conhecer a matriz de placas e o resultado da Fase 1.

## 9. Métricas e protocolo de comparação

### Instrumentação obrigatória

| Métrica | O que demonstra |
|---|---|
| FPS recebidos, decodificados, submetidos e apresentados quando observável | Localiza perdas e evita confundir submissão com exibição |
| Idade do frame desde chegada ao app | Revela acúmulo interno, sem alegar idade desde o sensor/fonte |
| Duração de callback, decode, conversão, upload e GPU | Localiza custo de processamento |
| Frames pendentes e em voo | Revela backlog em CPU/GPU/apresentação |
| Ocupação do ring e buffers nativos | Separa capacidade, reserva e atraso efetivo |
| Underruns, overflows, descartes e descontinuidades | Explica falhas e políticas de recuperação |
| Correção de taxa e estimativa de drift | Mostra estabilidade entre relógios |
| Diferença A/V e base de sua estimativa | Evita tratar chegada ao app como sincronismo físico |
| CPU, GPU e memória ao longo do tempo | Verifica sustentação da carga e vazamentos |

Exportar p50, p95 e p99 por etapa; evitar apenas médias. O retorno de `present()` não prova que o pixel já apareceu na tela. Medir idade do frame, fila da GPU e eventos de apresentação quando disponíveis. Quando a API entregar apenas frames já decodificados, registrar esse início de observação: o decode anterior ao callback não está incluído na medição interna e precisa ser considerado na comparação externa.

### Metas iniciais propostas

- No máximo um frame completo pronto pendente, além dos recursos limitados em processamento/uso.
- Nenhuma fila sem limite de capacidade e política de descarte/recuperação.
- Nenhum bloqueio de vídeo causado por operações exclusivas de inicialização, captura, saída ou reconexão de áudio.
- Em condições sustentadas de um modo suportado, ausência de crescimento progressivo de latência e perdas evitáveis.
- Como alvo inicial, p95 entre chegada do sample original e submissão GPU abaixo de um período da fonte, incluindo decode quando houver. Essa meta precisa acompanhar medidas de apresentação; sozinha não demonstra baixa latência externa.
- Áudio: começar com pequena reserva expressa em períodos reais do dispositivo e buscar o menor valor estável, documentando o custo. Não impor um número universal de milissegundos a todas as placas.
- Qualidade: nenhuma alteração silenciosa de resolução, FPS, profundidade, chroma, faixa ou canais.

Metas de latência externa e offset A/V devem ser fechadas por combinação de placa, modo, máquina, tela e saída de áudio após o baseline. Não publicar “zero ms” ou “mais rápido que OBS” antes dessa comparação.

### Comparação justa

No Windows, comparar aplicativo, OBS e Veyra. No macOS, comparar aplicativo, OBS e o protótipo nativo; o Veyra examinado não fornece um player macOS equivalente.

Usar a mesma fonte, placa, porta, modo efetivo, monitor, taxa de atualização e saída de áudio. Executar os programas separadamente quando disputarem o dispositivo. OBS: preview/projetor, sem filtros/gravação e buffering configurado para a comparação. Veyra: efeitos, frame generation e aprimoramentos desligados; registrar qualquer pacing ainda ativo.

Para vídeo externo, usar evento visual controlado e câmera de alta velocidade ou fotodiodo; um caminho direto/splitter de referência deve ter seu próprio atraso e o da tela considerados. Para áudio, usar impulso conhecido e aquisição/loopback externo apropriado. Para A/V, usar flash e clique correspondentes. Relatar resolução temporal, condições e incerteza do instrumento.

### Casos de teste com risco real

- 59,94/60 fps e taxas maiores quando oferecidas; monitor com refresh diferente.
- Formatos crus e comprimidos, tamanhos/strides e planos distintos.
- Padrões de faixa preta/branca, gradientes, chroma fino, matriz e ordem de canais.
- Comparação de conversão GPU com referência numérica e tolerância documentada.
- Relógios simulados com pequenas diferenças de taxa, jitter e descontinuidades.
- Remoção/reconexão USB; perda/retorno HDMI; mudança de resolução; dispositivo ocupado.
- Troca/desconexão da saída de áudio durante jogo; permissões negadas e concedidas.
- Suspensão/retomada; mudança de monitor/fullscreen; perda de dispositivo GPU.
- Sobrecarga temporária de CPU/GPU e recuperação sem reproduzir backlog antigo.

Testes automatizados devem validar esses contratos e regressões. CI e dispositivos sintéticos não substituem a medição de placa, monitor e áudio físicos.

## 10. Escopo da primeira entrega utilizável

Incluir seleção de vídeo, áudio opcional e saída; formatos suportados explícitos; preview/tela cheia; preservação de proporção; volume/mute; perfis persistentes; reconexão; diagnóstico local; SDR validado e suporte adicional conforme a matriz concluída.

Gravação, streaming, cenas, plugins, IA, super-resolução e interpolação não são dependências desse primeiro objetivo. A experiência principal deve ser independente de login e conexão de rede.

O primeiro marco demonstrável é **imagem fiel e de baixa latência em Windows e macOS, seguida de áudio que não altera o caminho de vídeo**. Polimento visual vem depois da validação desses contratos.

## 11. Instrução pronta para entregar ao agente

> Implemente um aplicativo desktop em Rust para Windows e macOS dedicado a jogar pela imagem de uma placa de captura, com entrada e saída de áudio selecionáveis. Use este documento como plano técnico.
>
> Antes de fixar a arquitetura, estude a implementação de https://github.com/obsproject/obs-studio e https://github.com/Likely7/Veyra-NRVideo. Registre commits e dependências relevantes. Leia os callbacks de captura, filas, buffers, clocks, decodificação, conversão de cor, renderização, apresentação e monitoramento de áudio. Produza os relatórios indicados na seção 3 com referências a arquivo e símbolo.
>
> Construa dois caminhos independentes. No modo padrão, vídeo nunca espera áudio. Mantenha no máximo um frame completo pronto pendente, com pool limitado e ownership seguro; trate separadamente as dependências dos codecs comprimidos. Áudio usa callbacks próprios, buffer limitado e controle de drift. Diferencie jitter, drift e offset audiovisual.
>
> Preserve os dados que a placa entrega nos modos anunciados. Verifique solicitado, negociado e recebido. Não reduza silenciosamente resolução, FPS, chroma ou profundidade. Metadados desconhecidos devem ser identificados. Valide SDR e depois 10-bit/HDR antes de anunciar cada modo.
>
> Prove captura e apresentação em ambos os sistemas antes de desenvolver a interface completa. Compare os backends com hardware. Não assuma que wgpu, CPAL, zero-copy, hardware decode ou modo exclusivo terão automaticamente o melhor resultado. Meça a integração de vídeo e controles na janela final.
>
> Instrumente filas, cópias, timestamps, apresentação, áudio e p50/p95/p99. Separe métricas internas de latência óptica/acústica ponta a ponta. Compare OBS e Veyra com configurações equivalentes onde disponíveis. Execute testes de drift, sobrecarga e reconexão; crie gerações independentes por pipeline para invalidar callbacks antigos. Se hardware ou driver compartilhado exigir reinicialização conjunta, registre a causa.
>
> Entregue código, builds reproduzíveis, relatórios de decisão, matriz de compatibilidade e resultados verificáveis. Avance por fases após verificar seus critérios. Declare exatamente o que foi medido, simulado ou permanece dependente de hardware. Trate “sem delay” como uma meta de menor latência prática, sem afirmar latência literalmente zero.

## Referências primárias

[O1]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/win-dshow/win-dshow.cpp
[O2]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/mac-avcapture/OBSAVCapture.m
[O3]: https://docs.obsproject.com/reference-sources
[O4]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/obs-source.c
[O5]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/obs-video.c
[O6]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/audio-monitoring/win32/wasapi-output.c
[O7]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/audio-monitoring/osx/coreaudio-output.c
[O8]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/win-dshow/ffmpeg-decode.c
[V1]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/CMakeLists.txt
[V2]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/CaptureCardSource.cpp
[V3]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/pipeline/CaptureUploadFrame.h
[V4]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/WasapiAudioInput.cpp
[V5]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/sink/CaptureAudioSession.cpp
[V6]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/source/CaptureFormatRank.h
[V7]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/CaptureCompressedDecoder.cpp
[V8]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/engine/LivePresentationTiming.h
[P1]: https://learn.microsoft.com/en-us/windows/win32/medfound/using-the-source-reader-in-asynchronous-mode
[P2]: https://learn.microsoft.com/en-us/windows/win32/medfound/mf-low-latency
[P3]: https://learn.microsoft.com/en-us/windows/win32/medfound/mf-source-reader-d3d-manager
[P4]: https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio
[P5]: https://learn.microsoft.com/en-us/windows/desktop/coreaudio/exclusive-mode-streams
[P6]: https://developer.apple.com/library/archive/technotes/tn2445/_index.html
[P7]: https://developer.apple.com/documentation/technotes/tn3121-selecting-a-pixel-format-for-an-avcapturevideodataoutput
[P8]: https://developer.apple.com/documentation/corevideo/cvmetaltexturecachecreatetexturefromimage(_:_:_:_:_:_:_:_:_:)
[P9]: https://docs.rs/wgpu/30.0.2/wgpu/struct.Device.html#method.create_texture_from_hal
[P10]: https://docs.rs/wgpu/30.0.2/wgpu/type.SurfaceConfiguration.html
[P11]: https://github.com/RustAudio/cpal
[L1]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/README.rst
[L2]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/LICENSE

