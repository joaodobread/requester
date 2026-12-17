<img src="assets/requester.svg" width="96" alt="">

# Requester

Cliente de APIs para desktop, escrito em Rust com [egui](https://github.com/emilk/egui). Um único binário nativo, sem navegador embutido, sem login e sem nuvem.

[English](README.md)

![Requester](docs/screenshot.png)

## Instalar (Debian, Ubuntu e derivados)

Pelo repositório apt, para receber as versões novas junto com o `apt upgrade`:

```bash
sudo curl -fsSLo /usr/share/keyrings/requester.gpg https://joaodobread.github.io/requester/requester.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/requester.gpg] https://joaodobread.github.io/requester stable main" | sudo tee /etc/apt/sources.list.d/requester.list
sudo apt update && sudo apt install requester
```

Ou baixe o `.deb` em [Releases](https://github.com/joaodobread/requester/releases) e rode `sudo apt install ./requester_*.deb`. Precisa do Ubuntu 22.04, do Debian 12 ou mais novo, em x86-64.

## Compilar

Precisa do Rust 1.91 ou mais novo e de um compilador C.

```bash
cargo run --release      # compila e roda
./install.sh             # compila e instala em ~/.local, sem sudo
./dev.sh                 # para desenvolver: recompila e reabre a cada mudança no código
cargo test
```

## O que faz

- **Requests:** HTTP com qualquer método, GraphQL, WebSocket e respostas SSE ao vivo. Corpo em JSON, XML, texto, form, multipart com arquivos ou binário.
- **Organização:** pastas e subpastas, arrastar e soltar, filtro, abas e histórico das últimas 100 requests.
- **Autenticação:** Basic, Bearer e API key. Uma pasta pode definir a autenticação de tudo que está dentro dela.
- **Importa:** cURL (bash, Chrome e cmd do Windows), Postman v2.x, Insomnia v4 e v5, e o formato próprio. Dá para colar um cURL direto no campo de URL ou arrastar o arquivo para a janela.
- **Importa Swagger/OpenAPI** (3.x e 2.0, JSON ou YAML), de arquivo ou URL. Serve também o endereço da página do Swagger. Cada rota vira uma request com parâmetros e corpo de exemplo; `baseUrl` e os tokens ficam nas variáveis da pasta. Um `baseUrl` no ambiente ativo tem prioridade sobre o da pasta.
- **Rascunhos:** editar uma request não a altera até o Ctrl+S; o ponto laranja marca o que falta salvar. Rascunhos continuam lá depois de fechar o app, e ficam fora das exportações.
- **Exporta:** formato próprio, coleção e ambiente do Postman, e cURL.
- **Scripts:** JavaScript antes do envio e depois da resposta, com a API `pm` do Postman.
- **Idiomas:** inglês (padrão) e português. Troque em **⚙ → Language**.

## Variáveis

`{{nome}}` funciona em URL, parâmetros, cabeçalhos, autenticação e corpo. Digite `{{` para ver as sugestões. Quando o nome se repete, vale nesta ordem: ambiente ativo, pasta mais próxima, pastas acima, globais.

Uma variável sem valor bloqueia o envio se estiver na URL, em cabeçalhos ou na autenticação. No corpo, é enviada como está e gera um aviso.

**Parâmetros nomeados:** escreva `/users/:id` na URL e preencha `id` na aba Params. O valor é codificado para a URL.

## Geradores

| Exemplo | Resultado |
|---|---|
| `{{$uuid}}` | UUID v4 |
| `{{$presentDate}}` | hoje, `AAAA-MM-DD` |
| `{{$futureDate(7d)}}` | daqui a 7 dias |
| `{{$futureDate(1M, %d/%m/%Y)}}` | daqui a 1 mês, no formato indicado |
| `{{$pastDateTime(12h)}}` | 12 horas atrás, com fuso |
| `{{$randomInt(1, 6)}}` | inteiro entre 1 e 6 |
| `{{$randomCPF}}` | CPF com dígitos válidos |

Prazos: `s`, `min`, `h`, `d`, `w`, `M` (meses), `y`. A lista completa está no botão **$ Generators**.

A maioria também funciona sem chaves (`$uuid`). `$timestamp` e `$timestampMs` exigem `{{ }}`, porque `$timestamp` já tem significado no MongoDB. Na query do GraphQL só vale a forma com chaves, pois `$nome` é sintaxe da linguagem.

## Scripts

Cada request e cada pasta tem um script **Pre-request** (antes do envio) e um **Post-response** (depois da resposta). Os das pastas rodam primeiro, de fora para dentro. WebSocket só tem o de antes.

```js
// Pre-request: busca um token e guarda no ambiente
const login = await pm.sendRequest({
  url: "{{baseUrl}}/login",
  method: "POST",
  body: { mode: "raw", raw: { user: "eu", password: "{{password}}" } },
});
pm.environment.set("token", login.json().token);

// Post-response: testa e guarda valores
pm.test("Status é 200", () => pm.response.to.have.status(200));
pm.environment.set("pedidoId", pm.response.json().id);
```

| | |
|---|---|
| `pm.environment`, `pm.globals` | `get`, `set`, `unset`, `has`, `clear`, `toObject`; gravam de verdade |
| `pm.collectionVariables` | o mesmo, na pasta mais externa |
| `pm.variables` | lê de qualquer escopo; `set` vale só para este envio; `replaceIn` resolve `{{ }}` e geradores |
| `pm.request` | `url`, `method`, `headers`, `body`, `auth`; mudar no Pre-request muda o que é enviado, não a request salva |
| `pm.response` | `json()`, `text()`, `code`, `headers`, `responseTime`, `to.have.status()`… |
| `pm.test`, `pm.expect` | testes com as asserções do Chai; aparecem na aba Tests |
| `pm.sendRequest` | com callback ou `await` |
| `pm.execution.skipRequest()` | desiste do envio |
| `pm.cookies` | leitura |
| `console`, `setTimeout`, `atob`, `btoa` | o `console` aparece na aba Console |
| `CryptoJS` | MD5, SHA1, SHA256/384/512, HMAC, Base64, Hex, Utf8 |

Também valem os nomes antigos (`postman.setEnvironmentVariable`, `tests[...]`, `responseBody`) e `insomnia` no lugar de `pm`.

**Não tem:** `setNextRequest` e `runRequest`, `pm.vault`, `pm.visualizer`, AES no CryptoJS, `jsonSchema`, e bibliotecas como lodash, moment e cheerio. O que falta gera erro ou aviso no console, e uma asserção desconhecida falha em vez de passar.

Os scripts não leem arquivos nem executam programas, mas podem ler suas variáveis e acessar a rede. Confira os scripts de coleções de terceiros antes de enviar, ou desligue tudo nas configurações. Um script que roda 10 s sem pausa é interrompido.

## Usar a resposta de outra request

Em vez de um script, escreva `$response(Nome da request, $.campo)` em qualquer campo. Digite `$res` e escolha na lista: depois do primeiro envio, ela mostra os campos que a resposta tem.

| Exemplo | Valor |
|---|---|
| `$response(Login, $.token)` | um campo do JSON; `$.itens[0].id`, `$.itens[-1]` e `$['nome com espaço']` também valem |
| `$response(Login, header.Location)` | um cabeçalho |
| `$response(Login, status)` | o código de status |
| `$response(Login)` | o corpo inteiro |
| `$response(Login, $.token, 15min)` | o campo; se a resposta tiver mais de 15 minutos, envia o Login de novo. `0` envia sempre |

- Sem resposta ainda, ou se a última deu erro (400 ou mais), a outra request é enviada antes, sozinha, com os scripts dela.
- Cada ambiente tem as suas respostas: o token de um não vai para o outro. Elas ficam só na memória, até fechar o app.
- Se o nome se repete, inclua a pasta: `$response(Admin/Login, $.token)`. Ao renomear a request, mude também onde ela é citada.

## Conectar uma LLM (MCP)

O Requester também é um servidor MCP: uma LLM pode ler, criar, alterar e enviar suas requests. No Claude Code:

```bash
claude mcp add --scope user requester -- requester mcp
```

Outros clientes usam o JSON do botão **Copiar JSON**, nas configurações. Funciona com a janela aberta, em que você vê as mudanças na hora, ou fechada.

- **Segredos aparecem como `[hidden]`**: senhas, tokens, cookies e as variáveis, cabeçalhos e campos de resposta com nome de segredo. A LLM ainda pode enviar requests que os usam. Nas configurações dá para mostrar os valores ou desligar o acesso.
- O que ela envia é de verdade. Deixe o cliente da LLM perguntar antes de `send_request` e `delete_item`, principalmente em produção: uma request com o seu token pode ir para qualquer endereço.
- Ela não pode escolher arquivos do computador para enviar.
- Antes de cada exclusão feita por ela, os dados são copiados para `workspace.before-llm-delete.json`, na pasta de dados.

## Sincronizar computadores

**Sync**, na barra de cima, mantém dois ou mais computadores iguais por um repositório git, sem servidor. Crie um repositório **privado** e vazio, cole o endereço (`voce/requester-data` ou qualquer URL git) e faça o mesmo no outro computador. O app usa o `git` do sistema e o login que ele já tem (`gh auth login` ou chave SSH).

- Sincroniza sozinho depois de salvar e a cada 5 minutos. Rascunhos, histórico e configurações ficam em cada computador.
- Mudanças em campos diferentes se juntam. Se o mesmo campo mudou dos dois lados, você escolhe a versão.
- **Segredos não são enviados**: senhas e tokens da aba Auth, e cabeçalhos, parâmetros, campos de formulário e variáveis com nome de segredo (`token`, `senha`, `key`…). O 🔒 nas tabelas de variáveis muda isso para cada uma. Corpos JSON, scripts e notas vão como estão.

## Atalhos

| | |
|---|---|
| Ctrl+Enter | enviar, conectar ou mandar mensagem |
| Ctrl+S | salvar a request |
| Ctrl+T / Ctrl+W | nova aba / fechar aba |
| Ctrl+N | nova request na pasta atual |
| Ctrl+I | importar cURL |
| Ctrl+E | ambientes |
| Ctrl+F | buscar na resposta |
| F2 ou clique duplo | renomear |

## Dados

Tudo fica em `~/.local/share/requester/workspace.json`, gravado automaticamente (inclusive os rascunhos) e legível só pelo seu usuário. **Tokens e senhas são guardados sem criptografia**, e os arquivos exportados também os incluem. `REQUESTER_DATA_DIR` muda a pasta.

## Ainda não tem

OAuth 2, gRPC e um runner de coleções. Ao importar, o app avisa o que ficou de fora.

## Código

| | |
|---|---|
| `src/model.rs` | dados e árvore de pastas |
| `src/vars.rs` | variáveis e geradores |
| `src/urlparts.rs`, `src/prepare.rs` | da request editável ao que vai para a rede |
| `src/script/` | scripts: QuickJS em Rust e a API `pm` em `prelude.js` |
| `src/mcp.rs`, `src/ui/llm.rs` | servidor MCP e as suas ferramentas |
| `src/sync/` | sincronização: arquivos sem segredos, junção de mudanças e git |
| `src/i18n.rs` | idiomas; os textos ficam no lugar de uso, com `tr!` e `trf!` |
| `src/engine.rs` | envio HTTP, SSE e WebSocket |
| `src/curl.rs`, `src/interop/` | importação e exportação |
| `src/ui/` | interface |

`cargo test` roda tudo, incluindo testes que operam a interface. Eles precisam de uma GPU ou driver Vulkan por software apenas ao gravar imagens com `REQUESTER_SHOTS=pasta`.

## Publicar uma versão

Mude `version` no `Cargo.toml`, faça o commit e envie a tag:

```bash
git tag v0.1.0 && git push origin v0.1.0
```

O GitHub Actions testa, gera o `.deb`, cria a release e atualiza o repositório apt. Antes da primeira, o dono do repositório roda `./packaging/setup-apt.sh` uma vez, para criar a chave de assinatura.

## Licença

[MIT](LICENSE)
