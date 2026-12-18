# Guideline de UI

Uma regra por assunto. O código de tudo isto está em `src/ui/kit.rs`, e `tests/guideline.rs` falha quando uma tela foge dele.

## Regra geral

Tela nova usa as peças do `kit`. Se falta uma peça, ela entra no `kit`, e não na tela.

## Medidas

| O quê | Valor |
| --- | --- |
| Altura de botão, campo, seletor, aba e linha de lista | 28 |
| Espaço entre itens | 8 na horizontal, 6 na vertical |
| Espaço antes de uma seção | 8 |
| Margem de painel / de modal | 12 / 16 |
| Cantos | 6 em controles, 8 em menus, 10 em modais |
| Texto | 14 normal, 12 apoio, 18 título, 11 etiqueta de método, 13 código |

## Cores

Só as de `theme::Palette`.

- `accent`: a ação principal da tela, a aba ativa e o que ainda não foi salvo.
- `green`, `orange`, `red`: deu certo, atenção, erro ou exclusão.
- `muted`: apoio, ícones e o que está inativo.
- `purple`, `blue`, `known`: tipo de request, métodos e variáveis.

## Peças

| Preciso de | Uso |
| --- | --- |
| Ação principal (uma por tela ou modal) | `primary` |
| Outra ação | `ui.button`, ou `action` com ícone |
| Excluir ou perder algo | `danger` |
| Ação só com ícone | `icon_button`, sempre com a dica |
| Trocar de seção | `tab` e, embaixo, `line` |
| Ligar e desligar um modo | `toggle` |
| Opção em uma configuração | `checkbox` |
| Campo de texto | `field`; para filtrar ou buscar, `search` (`search_icon` quando o ícone é outro) |
| Escolher um de vários | `combo`, com `choice` em cada opção. Uma seta aparece quando há mais opções |
| Item de lista | `row` |
| Método ou tipo da request | `tag` |
| Título de seção | `section` |
| Texto de apoio | `help` |
| Aviso, erro | `note` |
| Lugar ainda sem conteúdo | `empty` |

## Ícones

Só os da Phosphor (`kit::icon`), nunca emoji nem caractere solto. A mesma ideia usa sempre o mesmo ícone.

## Modais

- Três larguras: `Size::S` (perguntas), `Size::M` (formulários) e `Size::L` (listas com detalhe).
- Título à esquerda, fechar à direita. Esc e clicar fora também fecham.
- Ações no rodapé (`footer`), à direita: cancelar e, por último, a principal.
- Criar qualquer coisa passa pelo modal “Novo”. Não há menus paralelos de criação.

## Textos

- Sempre nos dois idiomas, com `tr!`.
- Só a primeira palavra com maiúscula. Botão diz a ação: “Excluir”, e não “OK”.
- “…” no fim quando o botão abre outra janela antes de fazer algo.
- Toda ação do app também está na busca do Ctrl+P.
