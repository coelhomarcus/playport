# Decisões a partir de OBS e Veyra

As observações vêm de leitura de código nos SHAs registrados nos relatórios do [OBS](obs.md) e do [Veyra](veyra.md). As decisões abaixo têm hipóteses de validação no [protocolo de compatibilidade](../compatibility.md).

| Mecanismo | Decisão | Evidência exigida |
| --- | --- | --- |
| Callbacks de mídia separados | Adotar. Separar também inicialização, recuperação e geração. | Comparar frames e percentis durante troca, falha e retorno de áudio. |
| Latest-frame sem buffering | Adaptar. Uma posição após decode e pool limitado independentemente da taxa de entrada. | Sob sobrecarga, contador de substituição cresce e a idade do frame volta ao basal. |
| Políticas de formatos por custo | Excluir seleção silenciosa. Usar modo exato e denunciar negociação diferente. | Comparar solicitado, ativo e entregue em cada abertura. |
| Decode por formato | Adaptar. MJPEG permite descartar imagens independentes. Codecs interframe exigem recuperação de dependências. | Injetar sobrecarga e descontinuidades e medir latência desde o pacote original. |
| Redução de chroma/profundidade no decode | Excluir do perfil de preservação. | Padrões de chroma e degraus de precisão em todos os formatos anunciados. |
| Upload nativo e IOSurface | Experimentar usando upload CPU→GPU como baseline. | Medir cópias, retenção do driver, fila e latência em cada GPU. |
| Filas e pacing de vídeo | Começar sem retenção por timestamps. Acrescentar suavização apenas se a comparação justificar e permitir escolha explícita. | Medir irregularidade e atraso óptico em monitores com refresh igual e diferente da fonte. |
| WASAPI por eventos e recuperação | Adotar como candidato Windows. Comparar API direta com biblioteca no macOS e Windows. | Medir período, ocupação, underruns e retomada. |
| Correção de clocks e ajuste com vídeo | Adaptar com estimador de drift e relógio da saída. Offset tem calibração própria. | Simular ppm, jitter e saltos, depois rodar 60 minutos com dispositivos físicos. |
| Autoalinhamento que depende da observação de vídeo | Excluir do caminho crítico de vídeo. Permitir atraso de áudio explícito. | Medir flash/clique e testar áudio desligado sem mudança de agendamento gráfico. |
| Integração com libobs, código do Veyra ou SDK de fabricante | Usar como referências de implementação. | Rever licença e validar ganho de compatibilidade se algum componente vier a ser incorporado. |
