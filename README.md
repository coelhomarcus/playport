# PlayPort

Protótipo de diagnóstico de vídeo para um player de placa de captura em Windows e macOS. O [plano técnico original](docs/plans/playport-plano-tecnico-original.md) define as fases. O estado verificado está em [docs/validation.md](docs/validation.md).

## Compilar e executar

Use Rust com `rustup`. O projeto fixa o toolchain e inclui o `Cargo.lock`. No Mac, instale o SDK via Xcode ou Command Line Tools. No Windows x64, use Rust MSVC com o Windows SDK e as ferramentas C++ de build.

```sh
cargo run --release --locked
```

Na primeira abertura, selecione a entrada, o modo de vídeo e, se quiser monitorar áudio, os dispositivos de entrada e saída. **Abrir prévia** salva o perfil depois que o primeiro quadro é submetido. A opção **Reabrir esta prévia ao iniciar** aplica o perfil na próxima execução. Se o modo salvo estiver indisponível, o aplicativo volta à seleção.

Use `--setup` para abrir a seleção mesmo quando houver um perfil automático. Para manter perfis diferentes, use `--setup --profile arquivo.json` ao configurar e `--profile arquivo.json` ao iniciar. O caminho padrão é `~/Library/Application Support/PlayPort/profile.json` no macOS e `%LOCALAPPDATA%\PlayPort\profile.json` no Windows. Os comandos de diagnóstico por índice continuam disponíveis.

Na prévia aberta por perfil, use **Dispositivos** ou **C** para editar a seleção na mesma janela. **Voltar à prévia** descarta a edição. **Aplicar** reabre apenas o fluxo cuja rota mudou.

Se a entrada de vídeo for desconectada durante a prévia, a imagem fica preta e o PlayPort tenta reabrir o mesmo dispositivo no modo salvo a cada segundo. O áudio mantém a sessão atual. Use **C** para escolher outra entrada enquanto a prévia aguarda. Se o dispositivo voltar sem oferecer o modo salvo, a janela retorna à seleção e mostra o erro.

```sh
cargo build --release --locked
cargo run --release --locked -- --list
cargo run --release --locked -- --synthetic nv12 --seconds 20 --report synthetic.txt
cargo run --release --locked -- --synthetic reconnect --seconds 9 --report reconnect.txt
```

Para abrir a fonte física, escolha os índices mostrados por `--list`. As entradas marcadas como indisponíveis estão fora do protótipo.

```sh
cargo run --release --locked -- --capture 0 0 --seconds 20 --report capture.txt
```

No macOS, a captura NV12 com buffers IOSurface também pode ser aberta pelo caminho experimental de importação Metal.

```sh
cargo run --release --locked -- --capture 0 0 --video-path iosurface --seconds 20 --report capture-metal.txt
```

`--video-path upload` seleciona o caminho padrão de cópia e upload. A escolha de `iosurface` exige um modo NV12 nativo e buffers IOSurface no macOS. Falhas de importação são registradas como erro.

O macOS pode pedir acesso à câmera ao abrir a entrada. Para verificar os pixels do shader e a importação de IOSurface em um Mac com Metal, execute `cargo test --locked -- --include-ignored`. O modo sintético aceita `nv12`, `yuy2`, `uyvy`, `mjpeg` e `p010`. Use `--hide-controls` para medir com a barra recolhida. Ao omitir `--seconds`, a janela fica aberta até ser fechada.

Os controles da janela permitem ajustar à área disponível, alternar 1:1 e entrar em tela cheia. **F11** alterna tela cheia, **Esc** volta à janela, **1** alterna a escala e **Tab** recolhe os controles. O modo 1:1 centraliza e recorta a imagem quando a área é menor que o vídeo.

## Pacote macOS para teste local

Em um Mac com as ferramentas de linha de comando do Xcode, instale os dois alvos Rust e gere o pacote universal.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
sh packaging/macos/package.sh
```

Extraia `target/dist/PlayPort-macos-universal.zip` e abra `PlayPort.app` pelo Finder. O pacote contém os executáveis Apple Silicon e Intel e as descrições de uso da câmera e do microfone. O macOS solicita acesso quando a respectiva entrada é aberta. Para rodar o diagnóstico com a cópia extraída, execute o comando a seguir na pasta onde ela está.

```sh
open -n -W PlayPort.app --args --synthetic nv12 --seconds 5 --report "$PWD/playport.txt"
```

O pacote usa assinatura ad hoc para teste local. Para distribuir publicamente fora da Mac App Store, a assinatura Developer ID e a notarização ainda precisam ser feitas. [Distribuição no macOS](https://developer.apple.com/macos/distribution/)

## Pacote Windows x64 para teste local

No Windows, com o SDK, o toolchain MSVC e Python 3 instalados, gere o ZIP portátil.

```powershell
rustup target add x86_64-pc-windows-msvc
python packaging/windows/package.py
```

Extraia `target/dist/PlayPort-windows-x64-msvc.zip` e execute `PlayPort.exe`. O ZIP contém o executável sem assinatura para teste local. O alvo de teste é Windows 11 x64 com D3D12 e Media Foundation. Se faltar o runtime MSVC, use o redistribuível x64 da Microsoft. [Redistribuível do Visual C++](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist)

Para conferir vídeo sintético e gerar um relatório local, execute na pasta extraída.

```powershell
.\PlayPort.exe --synthetic nv12 --seconds 5 --report playport.txt
```

O workflow **Testes e pacotes** do GitHub Actions compila em macOS Apple Silicon e Windows x64, executa os testes sem GPU física e disponibiliza os ZIPs como artefatos da execução. O job Windows também abre o executável extraído com `--help`.

## Atualizações pelo GitHub Releases

As cópias baixadas dos [releases do PlayPort](https://github.com/coelhomarcus/playport/releases) buscam atualizações em segundo plano ao abrir o aplicativo. Uma versão estável mais nova de um release imutável é instalada no mesmo local após a conferência do SHA-256. O aviso na janela indica quando reabrir o PlayPort. O perfil permanece na pasta de configuração do usuário. A atualização exige permissão de escrita onde o aplicativo foi extraído.

Use `--update` no executável de um release para forçar a verificação pelo terminal. Defina `PLAYPORT_NO_UPDATE=1` para desativar a atualização. Builds executados pelo Cargo e ZIPs de CI sem tag têm a atualização desativada.

Para lançar, atualize a versão em `Cargo.toml` e `Cargo.lock`, faça commit e envie a tag correspondente, por exemplo `v0.1.1`. Após os testes, o workflow publica o release com os dois ZIPs e o executável Windows usado pelo atualizador. O pacote macOS continua com assinatura ad hoc. Developer ID, notarização e assinatura Windows ainda precisam ser configurados para a distribuição pública.

## Monitorar áudio

```sh
cargo run --release --locked -- --list-audio
cargo run --release --locked -- --capture 0 0 --audio-input default --audio-output default
```

A prévia abre com o áudio desligado por padrão. Informe uma entrada ou saída para ativar a monitoração. Use os IDs de `--list-audio` para fixar os dispositivos, ou `default` para usar o padrão do sistema. O macOS pode pedir acesso ao microfone. A monitoração aceita PCM mono ou estéreo, pode duplicar mono em duas saídas estéreo e converte entre taxas nativas de 8 a 192 kHz.

O áudio usa resampling adaptativo para acompanhar o relógio da saída. `--audio-bypass` desliga a conversão e a correção de taxa e exige taxas nativas iguais. Para calibrar o alinhamento, meça um flash e um clique correlatos na tela e na saída de áudio. Se o som sair 30 ms antes da imagem, acrescente `--audio-delay-ms 30` e repita a medição. O ajuste aceita 0 a 200 ms, dentro da capacidade disponível da fila para o par de dispositivos.

Com o áudio configurado, **A** alterna a monitoração, **R** reabre os mesmos dispositivos e **O** alterna a saída se `--audio-alternate ID` estiver configurado. `--audio-muted` mantém os callbacks e a fila ativos com saída silenciosa. `--audio-exercise` automatiza ativação, reabertura ou troca de saída, falha simulada e recuperação. Use `--seconds 24 --report audio.txt` para registrar todas as transições.

Use **Volume** e **Silenciar** na barra da prévia ou **M** para alternar o silêncio. O volume vai de 0 a 100% e atua só no áudio monitorado pelo PlayPort. Na linha de comando, `--audio-volume` e `--audio-muted` definem os valores iniciais. Em uma prévia aberta por perfil, alterações de volume e mute são salvas ao fechar a janela.

## Diagnóstico

O vídeo usa NV12, YUY2 ou UYVY de 8 bits, ou MJPEG quando o driver expõe o formato. A prévia aceita uma imagem JPEG completa por sample e a decodifica para RGBA8 antes do upload. Para exercitar esse caminho, execute `cargo run --release --locked -- --synthetic mjpeg --seconds 20 --report mjpeg.txt`. O relatório inclui o tempo de decodificação, a contagem de imagens JPEG decodificadas e falhas de decodificação. A validação de MJPEG com hardware de captura está pendente.

O aplicativo verifica resolução, formato e layout entregue. Mudanças de layout cru encerram a captura com diagnóstico. Erros de decodificação JPEG descartam o sample afetado. A prévia SDR usa o vizinho mais próximo. No caminho YUV de 8 bits, usa faixa limitada quando desconhecida e matriz BT.601 até 576 linhas ou BT.709 acima disso quando o metadado está ausente. A identificação da inferência aparece no relatório.

`--preview-p010` habilita a captura experimental P010 via upload. O modo deve declarar matriz e primárias BT.709, faixa nominal e função de transferência SDR. A janela usa uma superfície SDR de 8 bits por padrão. `--sdr-surface-10bit` exige uma superfície RGB10A2 em sRGB e encerra com diagnóstico quando a combinação está indisponível. Os formatos de captura P010 aguardam validação física.

```sh
cargo run --release --locked -- --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010.txt
```

`--synthetic hdr-pq` exibe um padrão P010 de faixa limitada em uma superfície RGB10A2 com BT.2100 PQ explícito. O padrão tem degraus de cinza de 0 a 1.000 cd/m² codificados no sinal e patches de cor BT.2020. `--synthetic hdr-hlg` gera um padrão de luz relativa da cena e usa uma superfície BT.2100 HLG. As janelas HDR omitem a barra de controles SDR. **F11**, **Esc** e **1** continuam disponíveis. O relatório registra o espaço de cor aplicado e os dados de HDR informados pelo sistema.

Em um backend com superfície PQ, `--hlg-to-pq` converte uma fonte HLG para PQ usando a tela de referência BT.2100 de 1.000 cd/m², preto de 0 cd/m² e gama 1,2. A conversão precisa ser solicitada explicitamente. [Recomendação ITU-R BT.2100](https://www.itu.int/rec/R-REC-BT.2100)

```sh
cargo run --release --locked -- --synthetic hdr-pq --seconds 12 --report hdr-pq.txt
cargo run --release --locked -- --synthetic hdr-hlg --seconds 10 --report hdr-hlg.txt
cargo run --release --locked -- --synthetic hdr-hlg --hlg-to-pq --seconds 10 --report hlg-to-pq.txt
```

Na captura, `--capture-hdr pq` e `--capture-hdr hlg` habilitam a prévia experimental de modos P010 de faixa limitada com primárias BT.2020, matriz BT.2020 NCL e a transferência correspondente. Use `--list` para localizar o modo marcado com HDR. Para receber HLG e exibir em PQ, combine `--capture-hdr hlg --hlg-to-pq`. A captura HDR usa upload e depende de validação com uma placa HDMI real. Os metadados estáticos de masterização e a luminância efetiva do painel permanecem pendentes.

O relatório local inclui modo solicitado e negociado, timestamp e strides do primeiro sample submetido pela aplicação, contagem de quadros, descartes, bytes copiados, tempo de oclusão da janela e percentis das etapas observadas. Nas capturas IOSurface, também registra o tempo de importação e retenção e o pico de imagens retidas. A conclusão da GPU é aferida pelo callback de conclusão da fila. O scanout e a latência física permanecem sem medição.

Após dois segundos sem receber quadros, a prévia sinaliza **Sem sinal de vídeo**. Se os callbacks chegarem sem produzir quadros válidos, o aviso indica isso separadamente. A prévia também sinaliza timestamps repetidos e, nos caminhos por upload, imagem sem alterações detectadas. Uma cena estática pode gerar esse último aviso. As mudanças de estado aparecem no relatório e o título da janela acompanha o aviso.

```sh
cargo run --release --locked -- --synthetic signal --seconds 17 --report signal.txt
```

Com áudio ativo, o relatório inclui as duas taxas nativas, drift e correção em ppm, ocupação do ring, atraso configurado, descontinuidades e recuperações. Para uma sessão longa, use `--seconds 3600 --report clocks.txt`. O relatório registra a ocupação após o callback de saída em intervalos de aproximadamente um minuto.

- [Pesquisa sobre OBS](docs/research/obs.md) e [Veyra](docs/research/veyra.md)
- [Comparação de mecanismos](docs/research/comparison.md) e [decisões de arquitetura](docs/architecture/decisions.md)
- [Matriz e protocolo de ensaio](docs/compatibility.md)
