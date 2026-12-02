# p2p-battleship

Projeto de batalha naval P2P para a disciplina
*Redes de Computadores: Aplicação e Transporte* do semestre 2026/2 da UNISINOS.

## Sumário

- [Estrutura do repositório](#estrutura-do-repositório)
  - [Como executar o projeto](#como-executar-o-projeto)
- [Regras do jogo](#regras-do-jogo)
  - [Tabuleiro](#tabuleiro)
  - [Frota](#frota)
- [Protocolo de comunicação](#protocolo-de-comunicação)
  - [Fluxo de comunicação na partida](#fluxo-de-comunicação-na-partida)
  - [Tratamento de erros e falhas](#tratamento-de-erros-e-falhas)
- [Demonstração de execução do jogo](#demonstração-de-execução-do-jogo)
  - [1. Tela inicial](#1-tela-inicial)
  - [2. Tabuleiro vazio](#2-tabuleiro-vazio)
  - [3. Posicionamento da frota](#3-posicionamento-da-frota)
  - [4. Troca de tiros](#4-troca-de-tiros)
  - [5. Finalização](#5-finalização)

### Demais artefatos

- [Relatório de execução](RELATORIO_EXECUCAO.md)

## Estrutura do repositório

O repositório possui três projetos, seguindo o padrão mono-repo:

- **battleship-core**: dependência com regras e execução do jogo
- **battleship-net**: dependência com implementação da comunicação entre peers
- **battleship-ui**: aplicação com interface gráfica

### Como executar o projeto

Caso já possua o binário, basta executá-lo e uma janela do prompt de comando irá
iniciar com a aplicação.

Para compilar o projeto, é necessário possuir uma instalação do Cargo e executar
o comando abaixo na raiz do projeto:

```bash
cargo build --release
```

Para compilar e executar, execute o comando:

```bash
cargo run --release
```

## Regras do jogo

Os jogadores se alternam: um tiro por vez, mesmo quando acerta. O anfitrião atira
primeiro. A posição dos navios nunca é enviada ao adversário durante a partida:
só no fim, para a conferência.

### Tabuleiro

- Grade 10x10
- Linhas: A a J
- Colunas: 1 a 10

Coordenadas são informadas no formato `<linha><coluna>`.

### Frota

| Código | Nome         | Casas | Quantidade |
| ------ | ------------ | ----- | ---------- |
| `PA`   | Porta-aviões | 5     | 1          |
| `EN`   | Encouraçado  | 4     | 1          |
| `CR`   | Cruzadores   | 3     | 2          |
| `DE`   | Destróieres  | 2     | 2          |

Navios são posicionados na horizontal ou vertical, sem sobreposição e respeitando os
limites do tabuleiro.

## Protocolo de comunicação

Protocolo **versão 1** de 4 de novembro de 2026.

| Mensagem    | Formato                                     | Função                                   |
| ----------- | ------------------------------------------- | ---------------------------------------- |
| `OLA`       | `OLA 1 <apelido>`                           | Apresentação após conexão                |
| `PRONTO`    | `PRONTO`                                    | Frota posicionada                        |
| `TIRO`      | `TIRO <seq> <coord>`                        | Tiro com índice da rodada e coordenadas  |
| `RESULTADO` | `RESULTADO <seq> (<resultado>) [FIM]`       | Resultado do tiro na rodada              |
| `FROTA`     | `FROTA (<navio>:<coord>)*`                  | Posicionamento de todos os navios        |
| `ERRO`      | `ERRO <motivo>`                             | Mensagem de erro na aplicação            |
| `RETOMAR`   | `RETOMAR <últ. seq env.> <últ. seq receb.>` | Mensagem de reconexão                    |
| `TCHAU`     | `TCHAU`                                     | Despedida antes de encerrar a partida    |

Possíveis resultados do `TIRO`:

- `AGUA`: tiro não acertou nenhum navio
- `ACERTOU`: tiro acertou um navio
- `AFUNDOU <navio>`: tiro acertou e afundou um navio

> Todas as mensagens são separadas pelo terminador de linha `\n`

### Fluxo de comunicação na partida

```mermaid
sequenceDiagram
    participant H as Anfitrião (escutar)
    participant C as Convidado (conectar)

    C->>H: Conexão TCP
    Note over H,C: Apresentação
    H->>C: OLA 1 apelido
    C->>H: OLA 1 apelido

    Note over H,C: Posicionamento da frota
    H->>C: PRONTO
    C->>H: PRONTO

    Note over H,C: Rodadas alternadas (iniciado pelo anfitrião)
    loop Até uma frota ser afundada
        H->>C: TIRO seq coord
        C->>H: RESULTADO seq AGUA | ACERTOU | AFUNDOU navio
        C->>H: TIRO seq coord
        H->>C: RESULTADO seq AGUA | ACERTOU | AFUNDOU navio
        opt Queda de conexão
            C-->>H: Nova conexão TCP (janela de 30 s)
            H->>C: RETOMAR ultimo_enviado ultimo_recebido
            C->>H: RETOMAR ultimo_enviado ultimo_recebido
            Note over H,C: Cada lado reenvia apenas o que o outro não recebeu
        end
    end
    Note right of H: Sem RESULTADO em 3 s, o TIRO é reenviado

    Note over H,C: Fim de jogo
    C->>H: RESULTADO seq AFUNDOU navio FIM
    H->>C: FROTA navio:coord:orientação ...
    C->>H: FROTA navio:coord:orientação ...
    Note over H,C: Cada lado confere a frota do outro com os resultados recebidos
    H->>C: TCHAU
    C->>H: TCHAU
```

### Tratamento de erros e falhas

| Motivo     | Quando é enviado                                                                                      |
| ---------- | ----------------------------------------------------------------------------------------------------- |
| `versao`   | `OLA` com versão diferente de `1`; em seguida a conexão é encerrada com `TCHAU`                       |
| `invalida` | Linha fora do formato: comando desconhecido, campos errados, `seq` ou coordenada inválidos, não UTF-8 |
| `turno`    | Mensagem válida fora de hora, como `TIRO` fora da vez do adversário ou `PRONTO` repetido              |
| `repetida` | `TIRO` com `seq` novo em uma casa já atingida                                                         |

Não geram `ERRO`: um `TIRO` com `seq` repetido recebe de novo o mesmo `RESULTADO`
(sem contar o tiro duas vezes), um `RESULTADO` duplicado é ignorado e um `ERRO`
recebido só é exibido na tela.

- Sem `RESULTADO` em 3 s, o `TIRO` é reenviado e o jogador é avisado; após 5 reenvios
  sem resposta, a conexão é considerada perdida.
- Um par que some sem fechar a conexão é detectado pelo keepalive do TCP em cerca de 8 s.
- Queda durante a partida: o jogo pausa e o convidado tenta reconectar a cada 1 s, por até
  30 s. Depois de reconectar, cada lado reenvia só o que faltou (o `TIRO` pendente, ou a
  `FROTA` se a partida já tinha acabado). Sem reconexão em 30 s, a partida é abandonada.
- Queda antes de os dois lados enviarem `PRONTO`: a partida é encerrada.

## Demonstração de execução do jogo

### 1. Tela inicial

Jogadores definem seu apelido e iniciam o jogo em um dos dois modos disponíveis:

- *Conectar \<IP\>*: conecta com outro jogador aguardando no modo *host*
- *Host*: aguarda conexão do jogador

![Tela inicial](docs/app_01_home.png)

### 2. Tabuleiro vazio

Os tabuleiros iniciam vazios, permitindo que cada jogador posicione
sua frota de navios. Cada navio pode ser rotacionado em 90º pressionando
a tecla `R` e confirmado com a tecla `Enter`.

![Tabuleiro vazio](docs/app_02_blank-board.png)

### 3. Posicionamento da frota

Após o posicionamento da frota, é necessário confirmar o tabuleiro
pressionando a tecla `Enter` para iniciar o jogo.

![Posicionamento da frota](docs/app_03_positioning.png)

### 4. Troca de tiros

A troca de tiros inicia pelo *host*. A seleção das coordenadas pode
ser definida pelas teclas de seta no tabuleiro do adversário ou
digitada na área de comandos da aplicação no formato *\<linha\>\<coluna\>*.

Tiros na água são representados por um círculo azul.

Tiros em navios são representados por um *X* amarelo.

Tiros que afundam navios são representados pela sigla do navio em vermelho.

![Troca de tiros](docs/app_04_shooting.png)

### 5. Finalização

Quando todos os navios forem afundados, a aplicação indica o vencedor e
exibe ambos os tabuleiros com todos os navios posicionados.

#### Tela de vitória

![Vitória](docs/app_05_win.png)

#### Tela de derrota

![Derrota](docs/app_06_lose.png)
