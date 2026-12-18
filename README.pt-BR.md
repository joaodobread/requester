<img src="assets/requester.svg" width="96" alt="">

# Requester

Cliente de APIs para desktop, escrito em Rust com [egui](https://github.com/emilk/egui). Um único binário nativo, sem navegador embutido, sem login e sem nuvem.

[English](README.md)

![Requester](docs/screenshot.png)

## Instalar

Cada versão tem os instaladores em [Releases](https://github.com/joaodobread/requester/releases).

| Sistema | Arquivo | |
|---|---|---|
| Debian, Ubuntu | `.deb` | `sudo apt install ./requester_*.deb`, ou o repositório apt abaixo |
| Arch, Manjaro | `.pkg.tar.zst` | `sudo pacman -U requester-*.pkg.tar.zst` |
| macOS 11+ | `.dmg` | Abra e arraste o Requester para Aplicativos |
| Windows 10+ | `-setup.exe` | Execute; não precisa de administrador |

Os arquivos de macOS e Windows **não têm assinatura** de um certificado pago, então o sistema avisa na primeira vez. No macOS, abra **Ajustes do Sistema → Privacidade e Segurança** e clique em **Abrir Mesmo Assim**. No Windows, clique em **Mais informações → Executar assim mesmo**.

### Repositório apt

Pelo repositório apt, para receber as versões novas junto com o `apt upgrade`:

```bash
sudo curl -fsSLo /usr/share/keyrings/requester.gpg https://joaodobread.github.io/requester/requester.gpg
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/requester.gpg] https://joaodobread.github.io/requester stable main" | sudo tee /etc/apt/sources.list.d/requester.list
sudo apt update && sudo apt install requester
```

O `.deb` precisa do Ubuntu 22.04, do Debian 12 ou mais novo, em x86-64.

### Linux sem sudo

Instala, ou atualiza, só para o seu usuário, no Debian, no Ubuntu e derivados:

```bash
curl -fsSL https://raw.githubusercontent.com/joaodobread/requester/main/packaging/install-user.sh | sh
```

### Atualizações

Quando sai uma versão nova, o botão **Atualizar** aparece na barra de cima e diz como instalar. O app pergunta ao GitHub uma vez por dia, sem enviar nenhum dado seu; dá para desligar nas configurações.

## Compilar

Precisa do Rust 1.91 ou mais novo e de um compilador C.

```bash
cargo run --release      # compila e roda
./install.sh             # compila e instala em ~/.local, sem sudo
./dev.sh                 # para desenvolver: recompila e reabre a cada mudança no código
cargo test
```

## O que faz

- **Requests:** HTTP com qualquer método, GraphQL, gRPC, WebSocket e respostas SSE ao vivo. Corpo em JSON, XML, texto, form, multipart com arquivos, Protobuf ou binário.
- **Organização:** pastas e subpastas, arrastar e soltar, filtro, abas e histórico das últimas 100 requests.
- **Autenticação:** Basic, Bearer e API key. Uma pasta pode definir a autenticação de tudo que está dentro dela.
- **Importa:** cURL (bash, Chrome e cmd do Windows), Postman v2.x, Insomnia v4 e v5, e o formato próprio. Dá para colar um cURL direto no campo de URL ou arrastar o arquivo para a janela.
- **Importa Swagger/OpenAPI** (3.x e 2.0, JSON ou YAML), de arquivo ou URL. Serve também o endereço da página do Swagger. Cada rota vira uma request com parâmetros e corpo de exemplo; `baseUrl` e os tokens ficam nas variáveis da pasta. Um `baseUrl` no ambiente ativo tem prioridade sobre o da pasta.
- **Rascunhos:** editar uma request não a altera até o Ctrl+S; o ponto laranja marca o que falta salvar. Rascunhos continuam lá depois de fechar o app, e ficam fora das exportações.
- **Exporta:** formato próprio, coleção e ambiente do Postman, Insomnia v4, OpenAPI 3 e cURL.
- **Chamada completa:** a aba **Prévia** mostra a URL, os cabeçalhos e o corpo com os valores no lugar das variáveis, antes de enviar. A aba **Enviado** da resposta mostra o que saiu.
- **Comentários no corpo JSON:** `//` e `/* */` ficam na request e são removidos no envio, assim como a vírgula que sobrar depois do último item.
- **Filtro de JSON** na resposta: digite `$.itens[*].id`, `$..id` ou `$.itens[?(@.preco > 10)].nome` e veja só aquilo. Ele continua valendo ao enviar de novo.
- **Cookies:** veja, edite e apague um a um (Ctrl+P, "cookies", ou nas configurações).
- **Prévia da resposta:** HTML, Markdown, CSV, texto e imagens, na própria janela. Nada da página é executado nem baixado; um clique abre no navegador, com o visual completo.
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

## Testes e suítes

A aba **Testes** de uma request diz o que esperar da resposta, sem código: status, tempo, corpo, um cabeçalho ou um campo do JSON (`$.itens[0].id`). As verificações e os `pm.test` dos scripts aparecem juntos no resultado.

Uma **suíte** roda várias requests e pastas em ordem, no ambiente ativo. Crie uma em **Suítes**, na barra lateral. Para testar só uma pasta, clique nela com o botão direito e escolha **Rodar testes**. Uma request sem testes passa quando o status é menor que 400.

No terminal ou em CI:

```bash
requester test "Fumaça" --file requester.json --env Homologação --var token="$TOKEN" --junit relatorio.xml
```

Sai com 0 se tudo passou, 1 se algo falhou e 2 se não deu para rodar. O arquivo vem de **Exportar → Tudo, formato Requester**; sem `--file`, usa os dados do app. **O arquivo inclui tokens e senhas salvos**: tire-os antes de pôr em um repositório e passe por `--var`.

## Documentação

**Docs**, na barra de cima, ou **Documentação…** no menu de uma pasta, mostra cada rota com parâmetros, corpo, campos e respostas, a partir das requests salvas e do que elas responderam.

- As respostas recebidas valem até fechar o app. **Guardar respostas** as salva como exemplo, uma por status; listas grandes ficam só com os primeiros itens.
- Exporta uma página HTML, em um arquivo só, ou OpenAPI 3 (para Swagger UI, Redoc e geradores de código).
- Senhas, tokens e campos com nome de segredo ficam de fora. Confira os outros dados dos exemplos antes de publicar: uma resposta real pode ter nomes e e-mails de pessoas.
- Os tipos são deduzidos dos exemplos.

## Usar a resposta de outra request

Em vez de um script, escreva `$response(Nome da request, $.campo)` em qualquer campo. Digite `$res` e escolha na lista: depois do primeiro envio, ela mostra os campos que a resposta tem.

| Exemplo | Valor |
|---|---|
| `$response(Login, $.token)` | um campo do JSON; `$.itens[0].id`, `$.itens[-1]` e `$['nome com espaço']` também valem |
| `$response(Login, $.itens[*].id)` | uma lista em JSON; vale também `$..id` e filtros como `$.itens[?(@.ativo == true)].id` |
| `$response(Login, header.Location)` | um cabeçalho |
| `$response(Login, status)` | o código de status |
| `$response(Login)` | o corpo inteiro |
| `$response(Login, $.token, 15min)` | o campo; se a resposta tiver mais de 15 minutos, envia o Login de novo. `0` envia sempre |

- Sem resposta ainda, ou se a última deu erro (400 ou mais), a outra request é enviada antes, sozinha, com os scripts dela.
- Cada ambiente tem as suas respostas: o token de um não vai para o outro. Elas ficam só na memória, até fechar o app.
- Se o nome se repete, inclua a pasta: `$response(Admin/Login, $.token)`. Ao renomear a request, mude também onde ela é citada.

## GraphQL

Na aba Corpo de uma request GraphQL, **Carregar schema** busca o schema por introspecção, com a autenticação e os cabeçalhos da própria request.

- **Explorador:** marque campos e argumentos para montar a query. As variáveis entram na query e no JSON de variáveis. Clicar em um tipo abre a página dele, e **Tipos** busca no schema inteiro.
- **Editor:** sugere campos, argumentos, variáveis e valores enquanto você digita (`Ctrl+Espaço` abre a lista) e sublinha o que o servidor recusaria.
- **Várias operações:** escolha ao lado de **Formatar** qual será enviada.

O schema fica guardado em `schemas/`, na pasta de dados, e só é buscado de novo quando você pede (⟳). Servidores com a introspecção desligada não funcionam com o explorador, e subscriptions ainda não são enviadas.

O botão no canto direito das abas põe a resposta ao lado ou embaixo da request.

## gRPC e Protobuf

Em **Novo → gRPC**, escreva o endereço (`localhost:50051`) e clique em **Carregar métodos**: o servidor informa os serviços que tem, se a reflexão estiver ligada. Se não estiver, importe os arquivos `.proto`, pelo seletor acima da lista ou arrastando para a janela. O que eles importam vem junto.

- Escolher um método preenche a mensagem com um exemplo. Você escreve e lê em JSON, com variáveis, e um campo errado aparece antes de enviar.
- **TLS:** `https://`, `grpcs://` ou a porta 443 usam TLS. Um endereço sem nada na frente não usa.
- **Streaming:** a conversa aparece enquanto acontece. Se o método recebe várias mensagens, envie uma por vez e clique em **Encerrar**, ou escreva uma lista `[ … ]` para mandar todas de uma vez.
- **Status:** é o código do gRPC, então `0` é sucesso. Testes, scripts, `$response()` e suítes funcionam como em HTTP.
- **Metadados** ficam no lugar dos cabeçalhos. **Copiar grpcurl** dá o comando para o terminal.

Para uma API **HTTP que usa Protobuf**, escolha **Protobuf** na aba Corpo e diga quais mensagens vão e voltam. O corpo sai em binário, e a resposta aparece em JSON.

Os arquivos `.proto` ficam com as suas requests: entram na exportação e na sincronização. Arquivos só com extensões do `protoc` (como validação) funcionam, sem essas regras. gRPC-Web ainda não é aceito, e o formato do Postman não tem nenhum dos dois: ao exportar para ele, a mensagem vai como um corpo JSON.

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
- Mudanças em campos diferentes se juntam. Se o mesmo campo mudou dos dois lados, você escolhe a versão. As suítes e os exemplos da documentação também sincronizam.
- **Segredos não são enviados**: senhas e tokens da aba Auth, e cabeçalhos, parâmetros, campos de formulário e variáveis com nome de segredo (`token`, `senha`, `key`…). O 🔒 nas tabelas de variáveis muda isso para cada uma. Corpos JSON, scripts e notas vão como estão.

## Atalhos

| | |
|---|---|
| Ctrl+Enter | enviar, conectar ou mandar mensagem |
| Ctrl+S | salvar a request |
| Ctrl+T / Ctrl+W | nova aba / fechar aba |
| Ctrl+P | buscar uma request, rodar um comando ou colar um cURL e enviar |
| Ctrl+N | criar algo na pasta atual (Enter cria uma request HTTP) |
| Ctrl+I | importar cURL |
| Ctrl+E | ambientes |
| Ctrl+F | buscar na resposta |
| F2 ou clique duplo | renomear |

## Dados

Tudo fica em `workspace.json`, gravado automaticamente (inclusive os rascunhos), em `~/.local/share/requester` (Linux), `~/Library/Application Support/Requester` (macOS) ou `%APPDATA%\Requester` (Windows). **Tokens e senhas são guardados sem criptografia**, e os arquivos exportados também os incluem. `REQUESTER_DATA_DIR` muda a pasta.

## Ainda não tem

OAuth 2 e gRPC-Web. Ao importar, o app avisa o que ficou de fora.

## Código

| | |
|---|---|
| `src/model.rs` | dados e árvore de pastas |
| `src/vars.rs` | variáveis e geradores |
| `src/urlparts.rs`, `src/prepare.rs` | da request editável ao que vai para a rede |
| `src/script/` | scripts: QuickJS em Rust e a API `pm` em `prelude.js` |
| `src/checks.rs`, `src/ui/suites.rs`, `src/terminal.rs` | verificações, suítes e `requester test` |
| `src/docs.rs`, `src/ui/docs.rs` | documentação, HTML e OpenAPI |
| `src/jsonc.rs` | comentários no JSON |
| `src/ui/call.rs` | a chamada completa |
| `src/graphql/`, `src/ui/graphql.rs` | schema, leitura e edição da query; explorador e editor |
| `src/proto/`, `src/ui/proto.rs` | arquivos `.proto`, reflexão e chamada gRPC; métodos e mensagem |
| `src/mcp.rs`, `src/ui/llm.rs` | servidor MCP e as suas ferramentas |
| `src/sync/` | sincronização: arquivos sem segredos, junção de mudanças e git |
| `src/update.rs` | aviso de versão nova |
| `src/i18n.rs` | idiomas; os textos ficam no lugar de uso, com `tr!` e `trf!` |
| `src/engine.rs` | envio HTTP, SSE e WebSocket; o gRPC sai por `src/proto/grpc.rs` |
| `src/curl.rs`, `src/interop/` | importação e exportação |
| `src/ui/` | interface |

As regras da interface estão em [`docs/ui.md`](docs/ui.md), e um teste confere se as telas as seguem.

`cargo test` roda tudo, incluindo testes que operam a interface. Eles precisam de uma GPU ou driver Vulkan por software apenas ao gravar imagens com `REQUESTER_SHOTS=pasta`.

## Publicar uma versão

Mude `version` no `Cargo.toml`, faça o commit e envie a tag:

```bash
git tag v0.1.0 && git push origin v0.1.0
```

O GitHub Actions testa, gera os instaladores de cada sistema, cria a release e atualiza o repositório apt. Antes da primeira, o dono do repositório roda `./packaging/setup-apt.sh` uma vez, para criar a chave de assinatura.

## Licença

[MIT](LICENSE)
