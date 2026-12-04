# Compatibilidade e protocolo

## Matriz inicial

| Plataforma | Alvo proposto | Inventário disponível | Validação de homologação |
| --- | --- | --- | --- |
| macOS Apple Silicon | macOS 14 ou posterior | macOS 26.6.2 (25G83), SDK 26.5, Apple M1/Metal, LCD Retina 2560 × 1600, câmera FaceTime HD e áudio interno 48 kHz | FaceTime NV12 720p30 e 480p30 com upload e importação IOSurface. Áudio Core Audio com microfone integrado, alto-falantes e saída virtual. Placa UVC HDMI, monitor e áudio externos pendentes |
| macOS Intel | macOS 14 ou posterior, candidato | Equipamento Intel indisponível. Execução sintética do pacote x86_64 via Rosetta no Mac M1 | Execução e desempenho em Mac Intel pendentes |
| Windows x64 | Windows 11 com Media Foundation e D3D12 | Checagem cruzada MSVC e pacote x64 LLVM-MinGW inspecionado no Mac | Execução em Windows, GPU, endpoints WASAPI, placa HDMI e comparação DirectShow pendentes |

O inventário de 3 de dezembro de 2026 não encontrou placa de captura USB no Mac. A primeira matriz física deve incluir uma placa UVC que exponha 59,94 e 60 fps, uma placa com modo 4:2:2, áudio embutido e uma saída de áudio independente. Mínimos de sistema são propostas, sujeitos ao build e à execução no alvo efetivo.

## Protocolo reproduzível

1. Registre o modelo, firmware e driver da placa, conexão/porta, versão do sistema, GPU, display, refresh e versão/commit de cada aplicativo. Fixe fonte e cena entre as rodadas.
2. Enumere os modos, selecione um índice exato e guarde o modo solicitado, negociado, primeiro sample efetivo e contagens de erros. Teste 59,94 e 60 fps separadamente. Faça uma rodada com vídeo contínuo e outra de sobrecarga seguida de recuperação.
3. Após 30 s de aquecimento, faça três rodadas de cinco minutos por combinação. Guarde FPS recebido/submetido, p50/p95/p99 de estágio, drops, cópias, buffers em voo e tendência de CPU/GPU/memória. Anote se o início de observação é antes ou depois do decode.
4. Compare OBS no projetor sem filtros/gravação e com buffering anotado. No Windows, acrescente Veyra com efeitos, geração de frames e aprimoramentos desativados e anote o pacing. Abra um aplicativo de cada vez. No macOS, acrescente o caminho Metal nativo quando disponível.
5. Para latência externa, use fonte com flash controlado e câmera de alta velocidade ou fotodiodo. Calibre a diferença entre telas e o atraso do caminho direto de um splitter. Guarde pelo menos 100 eventos por condição, resolução temporal e incerteza instrumental. Para áudio e A/V, adicione clique correlato e aquisição/loopback externo.
6. Verifique crominância, faixa e orientação com padrões conhecidos. Faça testes de desconexão HDMI/USB, disputa de dispositivo, troca de monitor e suspensão. Quando houver áudio, repita com áudio desligado, ligado, trocado e desconectado. Estenda a matriz a sessões com pelo menos 60 minutos.

Resultados de execução entram em [docs/validation.md](validation.md). A janela de diagnóstico informa submissão e conclusão da GPU separadamente da exibição física.
