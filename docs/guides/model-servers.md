# Model servers

An agent can start on a model server of yours as well as on its cloud provider. The server can
run on this machine, on your network or on the internet. Ollama, LM Studio and anything else
that serves an OpenAI- or Anthropic-compatible API works, and
[agents.md](../agents.md#model-servers) lists the endpoint each agent needs.

## Setting one up

`umpio agent auth <agent>` offers "A model server", and so does `up` for an agent without a
credential. That option lists the servers answering on this machine with the models they serve,
or takes another address, and then writes this into the env's file:

```toml
[servers.mtplx]
url = "http://localhost:8000"   # as this machine reaches it; a trailing /v1 is fine
api = ["anthropic", "openai"]   # what it serves
# model = "qwen3-coder"         # the model agents use there unless their own `model` says
# context = 204800              # its context window in tokens, for agents that can't tell

[agents.claude]
model_server = "mtplx"          # what it starts on; without it, its cloud provider
model = "qwen3-coder"
```

`context` is the context window the server reported for the model you picked. If the server
reported none, write it yourself, because some agents can't find it out any other way
([Claude Code](../agents.md#model-servers) among them).

A model server is a [server](servers.md) like any other. The gate opens only its inference
endpoints and adds its token ([what the gate allows](servers.md#what-the-gate-allows)), and a
server on this machine runs outside the sandbox ([what it costs](servers.md#what-it-costs)).

## Cloud and server side by side

An env can keep its cloud credential and have servers too. In the first menu of
`umpio agent auth` you choose what the agent starts on, and the rest stays as it is. How you
switch between them depends on the agent:

| agent       | starts on                              | switching                                                              |
| ----------- | -------------------------------------- | ---------------------------------------------------------------------- |
| OpenCode    | `model_server`, else its cloud default | in the session: `/models` lists the servers' models beside the cloud's |
| Codex       | `model_server` (its default profile)   | per start: `codex --profile umpio-<server>`, `codex --profile cloud`   |
| Claude Code | `model_server`, else Anthropic         | none: one endpoint a session; `umpio agent auth` changes it            |

## Speed

Every request carries the agent's system prompt and tools, which come to 10–15k tokens, and a
local model reads all of them before it answers. With a 27B model on a Mac, a first turn takes
about 1.5 minutes. A server with prefix caching (MLX servers, vLLM, llama.cpp) answers later
turns in seconds. OpenCode sends less than Claude Code, and for headless runs
[smaller requests](headless.md#smaller-requests) cut Claude Code's requests to about 1k tokens.
