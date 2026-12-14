# Servers

Code in an env can call an API outside it, whether on this machine (speech or OCR on its GPU, a
backend you are developing), on your network or on the internet. The gate lets the env reach the
API's address and the paths you give, and adds its token on the way out, so the env never holds
the token.

```console
$ umpio server add -e stt http://localhost:9000 --name ocr --path '/v1/**' --token keyring:umpio/ocr
$ umpio server add -e stt http://localhost:8080 --name whisper --api openai
$ umpio server -e stt
```

The two `umpio server add` commands write this into the env's file:

```toml
[servers.ocr]
url = "http://localhost:9000"   # as this machine reaches it
paths = ["/v1/**"]              # what code may call; default: all under the url's path
# methods = ["POST"]            # default: every method on these paths
token = "keyring:umpio/ocr"     # any secret reference; none for a keyless server
# header = "x-api-key"          # where the token goes; default `authorization: Bearer`

[servers.whisper]
url = "http://localhost:8080"
api = ["openai"]                # a known API's inference endpoints instead of paths
```

A running env takes a change at once, and `umpio server rm -e stt ocr` removes a server.
[Configuration](../configuration.md) lists the other keys.

## What the gate allows

The gate allows only the server's host and port, on its paths and methods, and websockets only
with `ws`. The server's token goes to that port alone, and a host and port can belong to only
one server.

- **This machine.** The env calls the server as `host.docker.internal`, and its token may go
  over plain HTTP, since the request never leaves the machine. On Linux the server must listen
  on this machine's address, not only on 127.0.0.1.
- **Your network.** The server has a private address, or a host name given with `--private`.
  Its token goes only over HTTPS.
- **The internet.** A token goes only over HTTPS. For a token on every path of a host, with a
  placeholder that its client reads, use a
  [`[credentials.custom]`](env-vars.md#tokens-the-code-never-sees) instead.

A server on a model provider's host (`api.openai.com`, `api.anthropic.com`) keeps that
provider's guards. The gate refuses a request that asks the provider to fetch a URL or call an
MCP server, and it refuses `ws` too, because it can't read websocket messages. The provider's
credential with `server_tools = true` allows both ([agents](../agents.md#credentials)).

## Known APIs

`api` opens a known API's inference endpoints, and never the ones that store data or act on the
account ([which](../configuration.md#servers)). An Ollama pull, for example, stays closed
because it would reach a registry from your machine, past the gate. `umpio server add` names
what stays closed, and any other API works with `paths`.

A speech server (whisper.cpp, faster-whisper) takes `api = ["openai"]` too. Run it on this
machine to use its GPU, which an env doesn't reach. Agents start on a server with `anthropic` or
`openai` ([model servers](model-servers.md)), so an Ollama server for both agents and code that
calls Ollama's native API takes `api = ["openai", "ollama"]`.

## What it costs

A server on this machine runs with your privileges, outside the VM. Code in the env reaches its
API, and with it the server's request parsing. Sandboxing the server and keeping it up to date
is up to you.
