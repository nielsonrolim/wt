# wt

[English](README.md) · Português (Brasil)

Uma git worktree com bancos e porta web próprios, para qualquer app. `wt up feat/x` cria a worktree e clona os bancos de desenvolvimento do checkout principal (Postgres, MySQL/MariaDB, Redis/Valkey, SQLite). Por padrão cada clone ganha o próprio container; com `mode = "database"` a worktree ganha bancos lógicos próprios dentro da instância principal, sem container nenhum. O `wt` sobe cada clone numa porta livre e escreve o `.env` da worktree apontando para eles. `wt down` desfaz tudo, perguntando sobre o branch e mantendo-o por padrão.

## Por que isso existe

Duas branches no mesmo banco se atropelam: a migration de uma quebra a outra, os seeds se misturam, a suíte de testes paralela de uma derruba a da outra. Uma worktree resolve o código, mas não o banco. O `wt` dá a cada worktree uma cópia byte a byte do banco de desenvolvimento, isolada, em segundos (no APFS, com clonefile, ela não custa disco até alguém escrever nela). Onde um container é exagero, `mode = "database"` copia os bancos dentro da instância que já está rodando.

O que muda de app para app fica num `.wt.toml`; o que dá para descobrir sozinho (imagem, comando, credenciais, volume) é lido do container de origem.

## Instalação

Binários prontos para Linux x86_64 e macOS (Intel e Apple Silicon):

```bash
curl -fsSL https://raw.githubusercontent.com/nielsonrolim/wt/main/install.sh | sh
```

O script baixa o último release, confere o SHA-256 e instala `~/.local/bin/wt`. `WT_VERSION=v0.3.0` fixa um release e `WT_INSTALL_DIR` muda onde o binário vai.

Com Rust:

```bash
cargo binstall --git https://github.com/nielsonrolim/wt wt   # baixa o binário pronto
cargo install --git https://github.com/nielsonrolim/wt --locked   # compila do código
cargo install --path . --root ~/.local   # a partir de um clone; instala ~/.local/bin/wt
```

Requer `git` e `docker` (Docker Desktop, OrbStack ou colima). Usa, se estiverem instalados, `direnv` e `sqlite3`, e o Herdr só quando está configurado para isso (`up` segue `workspace`; `down` também usa o Herdr quando ele tem a worktree).

## Quick start

```bash
cd ~/Projects/minha-app            # o checkout principal, com o docker compose rodando
wt init                            # gera o .wt.toml a partir dos containers do compose
wt up feat/x                       # worktree + bancos clonados + porta web
cd ~/.herdr/worktrees/minha-app/feat-x && source .envrc
bin/dev                            # ou o que a app usar; lê PORT e DB_PORT do ambiente/.env
wt ls                              # lista as worktrees e o estado de cada uma
wt down feat-x                     # remove containers, volumes e checkout; o branch fica, a menos que você peça
```

## Comandos

### `wt up <branch> [--base REF] [--app NOME]... | [--all]`

Roda do checkout principal. Num monorepo, sobe o app padrão; `--app <nome>` (pode repetir, `default` é o app do topo) escolhe os apps, e `--all` sobe todos (veja "Vários apps num repo"). Um branch existente é feito checkout; um desconhecido é criado a partir de `--base` (padrão `HEAD`). Para um branch que já existe, `--base` é ignorado com um aviso. Rodar de novo é seguro: reaproveita a worktree, as portas e os volumes já clonados, e preserva o que você editou no `.env` da worktree.

Passos, nesta ordem, para cada app escolhido (só o app padrão sem `--app` nem `--all`); os passos 3 e 4 rodam app por app, e os passos 5 a 7 terminam cada fase em todos os apps antes da próxima:

1. Cria a worktree, uma vez para todos os apps, em `<root>/<slug>` (com `git worktree add`, ou via Herdr com `workspace = "herdr"` e o servidor respondendo). O slug é o branch em minúsculas, com qualquer outro caractere virando `-`, até 40 caracteres: `feat/ENG-12_x` → `feat-eng-12-x`. Um branch cujo slug já pertence à worktree de outro branch (`feat/x` e `feat-x`) é recusado.
2. Escolhe as portas: a porta web e uma por serviço, cada uma na sua faixa, pulando as que algum container (mesmo parado) publica, as que outra worktree de qualquer projeto já recebeu e as que têm algo escutando. Um serviço em `mode = "database"` não tem porta própria: usa a porta publicada da origem. Toda origem é resolvida antes, então origem ausente, porta não publicada (ou fora do loopback), banco estranho ou nome de banco de origem errado abortam antes do checkout e do estado. O mesmo vale para um `dir` de app que não é uma pasta no branch.
3. Escreve o arquivo de env de cada app (copiado do principal na primeira vez) e o `.envrc` dele (no `dir` do app).
4. Copia os arquivos SQLite e os caminhos de `app.copy`, e atualiza os de `app.refresh`.
5. Roda `hooks.setup` e depois confere o `dir` do primeiro hook de `after_services`.
6. Para cada serviço: clona o volume e sobe o container ou, com `mode = "database"`, copia os bancos lógicos dentro da instância de origem. Depois espera ficar pronto e confere que os dados vieram.
7. Roda `hooks.after_services`.

### `wt down [slug] [--keep-checkout] [--delete-branch] [--yes] [--force]`

Remove os containers e volumes da worktree, os bancos que ela copiou dentro da instância de origem, o checkout e o registro de portas. Na hora de tirar o checkout, pergunta se o branch também deve ser apagado, e o padrão é mantê-lo. Sem slug, usa a worktree em que você está (e pede para sair dela) ou mostra uma lista para escolher.

Proteções:

- Só remove recursos com as labels `wt.project` e `wt.slug` desta worktree (ou a de `docker.slug_label`, se configurada). Um container ou volume que só tem o nome esperado é recusado, a menos que você passe `--force`.
- Dropa um banco copiado quando o marcador dele nomeia este projeto e slug, ou quando ele não tem marcador mas o estado o lista com o nome exato que o `wt` dá a essa cópia (um reset do banco apaga o marcador). Um marcador que nomeia outro dono, ou um banco que só tem o nome esperado, é recusado sem `--force`. Todas as cópias são verificadas antes do primeiro drop, então uma recusa não dropa nada. Nunca dropa o banco de origem.
- Nunca remove um container de origem nem um volume montado nele.
- Recusa um checkout com mudanças não commitadas (`--force` passa por cima).
- Pede confirmação e, depois, sobre o branch. Sem terminal, exige `--yes` (ou `WT_YES=1`), que responde tudo com o padrão: mantém o branch.
- Roda os hooks `before_down` (veja Hooks) depois dessas respostas e antes da primeira remoção. Um hook que falha para o `down` sem remover nada; com `--force`, a falha vira um aviso e o `down` segue.
- Só oferece o branch quando o checkout desta worktree vai embora, e o apaga depois que o checkout sumiu. Um branch ainda em checkout em outro lugar — o principal incluído — nunca é tocado.
- Se o Docker estiver inalcançável, ou a origem parada e você passar `--force`, ou o container de origem tiver sumido, os bancos copiados não podem ser dropados: o `down` remove o checkout mas mantém o arquivo de estado, para uma execução posterior terminar o serviço. Uma origem parada sem `--force` faz o `down` parar com erro. O `wt` nunca inicia a origem.

`--keep-checkout` remove os containers, volumes e bancos copiados; a worktree e a porta web ficam, então não há branch sobre o que perguntar.

`--delete-branch` pula a pergunta e apaga o branch depois que o checkout sumiu, perdendo commits que nunca foram mergeados em lugar nenhum. Não dá para combinar com `--keep-checkout`.

### `wt ls`

```
SLUG    BRANCH  WEB   POSTGRES  REDIS  STATUS   DISK
feat-x  feat/x  3001  5433      6380   running  47.69MB+109B
```

| STATUS | Significado |
|---|---|
| `running` | todos os containers de pé |
| `partial` | parte dos containers de pé, ou parte dos bancos copiados registrados sumiu |
| `stopped` | containers criados, nenhum rodando |
| `shared` | sem container; todos os bancos copiados registrados no estado existem |
| `no-db` | checkout sem containers nem bancos copiados (`wt up <branch>`, ou `--app <nome>` num app extra, cria) |
| `ready` | app sem serviços, checkout presente |
| `unknown` | Docker inalcançável, ou uma instância de origem parada ou ausente, e o app tem bancos copiados, então o `ls` não sabe dizer |
| `orphan` | sobraram recursos, mas o checkout sumiu (`wt down <slug>`) |

`orphan` vem do sistema de arquivos e vence `unknown`; um container da worktree vence o veredito de banco, e uma origem parada ou ausente reporta `unknown` em vez de `no-db`. O `wt ls` nunca muda nada.

Com vários apps no `.wt.toml`, ou numa worktree que ainda tem um app que a config removeu, o `wt ls` acrescenta uma coluna `APP` e uma linha para cada app que a worktree tem: o app padrão (`-`) e todo extra que o arquivo de estado lista ou que está na label `wt.app` de um container ou volume, inclusive um app que a config não tem mais. Portas, status e disco de cada linha vêm dos containers, volumes e cópias daquele app, e o status descreve só aquele app; um app com serviços que foi registrado mas nunca subiu aparece como `no-db`. Uma cópia listada em dois apps aparece uma vez, no app com que o `wt down` a remove. O `wt ls` avisa sobre tudo que o `wt down` removeria e que nenhuma linha mostra: cópias sob uma chave do estado que não é nome de app, e um recurso cuja label `wt.app` não é nome de app.

### `wt init [--force]`

Escreve um `.wt.toml` a partir dos containers do docker compose deste repo (identificados pela imagem) e dos arquivos do repo: `Gemfile` → `bundle install`; `package.json` com `bun.lock`, `pnpm-lock.yaml`, `yarn.lock` ou nenhum deles → o install correspondente; `bin/rails` → `bin/rails db:prepare`; `*.sqlite3` ignorados pelo git em `storage/` e `db/` (exceto os de teste); `storage/` com mais do que o `.keep` → `app.copy`. Não sobrescreve um `.wt.toml` existente sem `--force`. Revise o arquivo antes do primeiro `wt up`.

## O `.wt.toml`

O `wt` procura, nesta ordem: o caminho em `WT_CONFIG`, `<checkout principal>/.wt.toml` e `~/.config/wt/<project>.toml` (para repos onde você não pode commitar o arquivo). Sem nenhum, `wt up` cria só a worktree, a porta web e o `.env`.

Todas as opções, com os padrões:

```toml
project = "<nome do diretório do checkout principal, normalizado como o compose faz>"
root = "~/.herdr/worktrees/<project>"     # onde as worktrees ficam, qualquer que seja o `workspace`
workspace = "git"           # "git" | "herdr" | "herdr-app": o que cria e mostra as worktrees

[app]
port_env = "PORT"           # chave que recebe a porta web; "" desliga a porta web
port_range = [3001, 3099]
env_file = ".env"           # relativo à raiz da worktree e dentro dela; copiado do principal na primeira vez, depois reescrito no lugar (0600)
envrc = true                # escreve .envrc exportando a porta web (pulado se o repo versiona um .envrc)
copy = []                   # caminhos não versionados (relativos à raiz da worktree, dentro dela) copiados do principal, nunca sobrescritos
refresh = []                # como copy, mas substituídos sempre que o arquivo do principal for diferente; nunca sobre o arquivo de env, o .envrc ou os arquivos SQLite do app

[services.postgres]         # as mesmas opções valem para [services.mysql] e [services.redis]
source = "<project>-postgres-1"   # o container de origem; o padrão é o nome que o compose dá
mode = "container"                # "database": copia bancos lógicos dentro da instância de origem
# databases = ["<origem>"]        # mode = "database": todos os bancos de origem a copiar; `database` é o atalho de um item
volume = "<detectado>"            # o volume de dados do source (só em mode = "container")
clone = true                      # false: volume vazio, ou bancos vazios no modo database
port_range = [5433, 5499]         # só em mode = "container"; o modo database usa a porta da origem
env = { DB_HOST = "127.0.0.1", DB_PORT = "{port}" }
database = "postgres"             # postgres em container mode: o alvo da conferência; no modo database, o atalho de um item
check_sql = "select 1"            # só postgres: a query dessa conferência; exige database em container mode e roda no primário no modo database
derived = []                      # só no modo database: bancos que a app cria a partir do nome de uma cópia, que o `down` dropa junto

[services.sqlite]
files = []                  # obrigatório: arquivos relativos à raiz da worktree, dentro dela

[docker]
legacy_names = false        # true: o clone do Postgres é <project>-wt-<slug> e o volume <project>-wt-<slug>-db
# slug_label = "myapp.worktree.slug"   # label extra com o slug; não definida por padrão

[hooks]
# dir = "apps/web"          # onde os hooks rodam, relativo à worktree; padrão: a raiz dela
setup = []                  # antes dos serviços
after_services = []         # depois que os serviços estão prontos
before_down = []            # wt down, depois da confirmação e antes de remover qualquer coisa

# [apps.<nome>]             # outro app de um monorepo; veja "Vários apps num repo"
# dir = "apps/<nome>"
```

### Serviços

A chave de `[services.<tipo>]` é o próprio tipo: `postgres`, `mysql`, `redis` ou `sqlite`. Qualquer outra é erro, e cada app tem no máximo um serviço de cada tipo. Uma tabela vazia, como `[services.postgres]`, basta quando o compose segue o padrão.

O clone não repete nada do compose no config: imagem, entrypoint, comando, variáveis de ambiente, usuário, diretório de trabalho, porta interna, diretório de dados, tamanho da memória compartilhada e ulimits são lidos do container de origem com `docker inspect`, então o clone sempre sobe exatamente como a origem. O clone também recebe os bind mounts da origem (arquivos de config, scripts de init), sempre somente-leitura, e os mounts tmpfs. Os outros volumes nomeados e qualquer coisa montada dentro do diretório de dados ficam de fora, para o clone nunca escrever em estado que pertence à origem. O volume de dados é o montado no diretório de dados padrão do tipo; se não houver, o único volume do container; se houver mais de um e nenhum no lugar padrão, use `volume`. Dados num bind mount não são suportados. Dados divididos entre mounts também não: o `wt up` recusa uma origem com algo montado dentro do diretório de dados (um bind de `pg_wal`, por exemplo) ou um Postgres com `POSTGRES_INITDB_WALDIR`, porque só o volume de dados é copiado e o clone subiria sem o resto. Use `clone = false` para dar a esse serviço um banco vazio. Quando a origem publica várias portas (3306 e 33060 do MySQL), o clone usa a porta padrão do tipo se ela estiver entre elas; senão, a menor porta TCP.

### Modo database

`mode = "database"` dá à worktree bancos lógicos próprios dentro da instância de origem, em vez de um container: nenhuma imagem sobe, nenhum volume é copiado e a origem nunca é parada. Vale para Postgres e MySQL/MariaDB. O Redis não tem bancos separados para copiar, e o SQLite já é um arquivo só: a cópia dele é o banco inteiro.

```toml
[services.postgres]
mode = "database"
databases = ["myapp_development", "myapp_cache"]
env = {
  DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database}",
  CACHE_URL    = "postgres://app:app@127.0.0.1:{port}/{database:myapp_cache}",
}
```

- `databases` lista todos os bancos de origem a copiar. `database = "x"` é o atalho de um item só; os dois juntos são erro. Com nenhum dos dois, o `wt` copia o único banco que o próprio env da imagem nomeia (`POSTGRES_DB`/`POSTGRES_USER`, `MYSQL_DATABASE`/`MARIADB_DATABASE`). Todos são copiados, então uma app com vários bancos lógicos não precisa de serviço extra.
- O primeiro item é o primário: `{database}` é a cópia dele, e `check_sql` roda nele. `{database:<origem>}` é a cópia de outro item. Pelo menos um valor de `env` neste modo precisa usar `{database}` ou `{database:<origem>}`, senão a worktree escreveria na origem; sem isso a config é recusada.
- Cada banco de origem vira `wt_<project>_<slug>__<origem>` (`wt_<project>_<slug>__<app>__<origem>` num app extra), sanitizado para `[a-z0-9_]` e com no máximo 63 bytes, com hash determinístico quando passaria disso. O nome não depende da ordem da lista, e dois nomes que caem no mesmo alvo são recusados.
- A posse é o próprio banco: uma cópia no Postgres carrega `wt.project`, `wt.slug` e `wt.complete` no comentário do banco; uma cópia no MySQL carrega isso numa tabela `__wt_meta`. Um marcador que nomeia outro projeto ou slug é recusado pelo `up` e pelo `down` (a menos que `--force`), assim como um banco sem marcador que o estado não lista. O banco de origem nunca é dropado.
- A cópia é um dump escrito num arquivo dentro do container e restaurado dele, então um dump que falhou não se confunde com uma cópia pronta. Postgres usa `pg_dump`/`psql`; MySQL usa `mysqldump`/`mysql` com `--single-transaction --routines --triggers --events` (`--set-gtid-purged=OFF` só no MySQL, não no MariaDB), e concede o usuário da app no banco novo.
- Re-runs reaproveitam uma cópia pronta. Um banco copiado pela metade (marcador `complete=0`) é dropado e copiado de novo, e só ele.
- Tarefas da app como `rails db:reset` ou o `migrate:fresh` do Laravel apagam o marcador. Uma cópia que o estado lista com o próprio nome continua sendo sua: com tabelas, o `up` avisa, mantém os dados e restaura o marcador; vazia, ela é copiada de novo, já que não há nada a perder. Por isso, no MySQL, a tabela `__wt_meta` também pode reaparecer depois de um reset.
- O Ctrl-C encerra o dump ou o restore que está rodando dentro da origem e deixa a cópia em `complete=0`. Se o `wt` morrer sem ter essa chance, o próximo `up` ou `down` encerra o script que ficou para trás antes de dropar a cópia.
- O `down` dropa todas as cópias registradas no estado, incluindo a de um banco que saiu de `databases` (o `up` avisa e mantém). `--keep-checkout` dropa as cópias e mantém o checkout. Se o container de origem sumiu, o `down` mantém o estado para uma execução posterior dropar as cópias quando o stack voltar.
- `derived` lista os bancos que a app cria a partir do nome de uma cópia, para que o `down` drope esses bancos também. Os testes paralelos do Rails, por exemplo, criam `<cópia>_0`, `<cópia>_1`… a partir do banco de teste: `derived = ["{database:myapp_test}_*"]`. Cada padrão tem exatamente um `{database}` ou `{database:<origem>}`; o texto em volta usa `[a-z0-9_]`, e o `*` (um ou mais desses caracteres) só pode vir depois do nome da cópia, então todo nome que casa começa com texto fixo e o nome, que carrega o projeto e o slug; o texto antes do nome não pode começar com `wt_`. Um `*` casa com qualquer palavra, não só números: um banco seu chamado `<cópia>_backup` casa com `{database}_*` e vai embora com a cópia. O `down` dropa o que casa e não tem marcador, deixa o que tem o marcador desta worktree para a entrada dele, recusa o que tem o marcador de outro dono sem `--force`, e nunca toca numa cópia ou numa origem. Dois projetos podem gerar o mesmo nome (`platform` + `coa-x`, `platform-coa` + `x`), então ele também pula todo nome que contém uma cópia listada no estado de outra worktree, de qualquer projeto, e não dropa nenhum banco derivado enquanto um desses arquivos de estado estiver ilegível (o estado é mantido, para um `down` posterior terminar). Só os estados no diretório de estado deste usuário são vistos: uma worktree cujo estado mora em outro lugar fica invisível para essa checagem. Um padrão gravado que não passa mais na validação, ou uma cópia cujo nome gravado não é o que o `wt` dá a esta worktree, faz o `down` recusar; com `--force`, ele dropa a cópia e ignora os padrões dela. O `up` grava os padrões com cada cópia no estado, então o `down` segue o que o `up` viu; um padrão tirado da config deixa de valer no próximo `up`.
- Uma cópia seguida por padrões `derived` recebe um nome curto o bastante para eles: tantos bytes quanto o texto fixo deles, com cada `*` contando 4, até 20. Acima de 63 bytes o Postgres trunca um nome sem avisar, e um nome derivado poderia cair em cima da própria cópia. Cópias sem padrões mantêm o nome. Adicionar `derived` a uma worktree cujo nome já estava perto do limite dá um nome novo à cópia: o `up` mantém a cópia antiga com um aviso, e o `down` dropa as duas; bancos que a app tinha derivado do nome antigo não são seguidos, então drope esses à mão.
- Trocar o modo de uma worktree é recusado, não migrado: o `up` para com erro e aponta `wt down <slug>` quando um container ou volume nosso (indo para o modo database) ou uma cópia registrada (voltando para container) está no caminho.
- A origem precisa publicar a porta no loopback: a worktree conecta em `127.0.0.1:<porta publicada>`. Uma porta de host efêmera muda quando o container é recriado; publique uma fixa se worktrees duradouras dependerem dela. Uma worktree mantém a porta registrada até o próximo `wt up`, que lê a nova porta publicada e reescreve o `.env`.

Limitações: as cópias são independentes, então referências entre bancos (uma view MySQL citando outro schema, FDW ou dblink no Postgres) continuam apontando para a origem. Roles são globais na instância. Bancos Postgres com locale provider ICU ou builtin são recusados; o `wt` copia só bancos libc (`LC_COLLATE`/`LC_CTYPE`). Não há clonefile: uma cópia lógica ocupa disco de verdade. Tabelas MyISAM não são transacionais, e DDL concorrente pode esperar o dump.

| | Postgres | MySQL/MariaDB | Redis/Valkey | SQLite |
|---|---|---|---|---|
| Imagens (`wt init`) | `postgres`, `postgis`, `pgvector`, `timescaledb` | `mysql`, `mariadb`, `percona` | `redis`, `valkey`, `keydb`, `redis-stack`, `redis-stack-server` | arquivos `*.sqlite3` |
| Diretório de dados | `/var/lib/postgresql/data`, `/var/lib/postgresql` (18+) | `/var/lib/mysql` | `/data` | — |
| Faixa de portas | 5433–5499 | 3307–3399 | 6380–6449 | — |
| `env` padrão | `DB_HOST`, `DB_PORT` | `DB_HOST`, `DB_PORT` | `REDIS_URL=redis://127.0.0.1:{port}/0` | — |
| Pronto quando | `pg_isready` por TCP | `mysqladmin ping` | `redis-cli ping` | — |
| Conferência | `select 1` em `database`, ou `check_sql` | ping | ping | — |
| Modo database | sim | sim | não (não há bancos separados) | n/a (a cópia do arquivo é o banco) |

Em `env`, `{port}` vira a porta do clone no host. Os valores usam `127.0.0.1`, não `localhost`: o clone publica só em IPv4, e o macOS resolve `localhost` para `::1` primeiro.

As faixas não se sobrepõem entre si nem com a porta web, e ficam todas acima da porta padrão de cada banco, para que um clone nunca ocupe a porta do stack principal.

### O banco principal durante o clone

Uma cópia byte a byte precisa do banco parado: um diretório de dados vivo tem páginas pela metade. Por isso o `wt up` para o container de origem (`docker stop`), copia o volume e o liga de novo. Ele fica fora do ar só pelos segundos da cópia, e volta mesmo se a cópia falhar ou você apertar Ctrl-C. Isso só acontece na primeira vez: um volume já clonado é reaproveitado nos re-runs. Um volume com a cópia pela metade (sem o marcador `.wt-clone-complete` nem o `.worktree-clone-complete` que scripts no estilo do `bin/worktree` escrevem) é descartado e copiado de novo, a menos que um container que não seja um helper de cópia do `wt` esteja usando esse volume: ele pode ter dados de verdade (uma worktree com `clone = false`, por exemplo), então o `wt up` para com erro e não mexe em nada. O Ctrl-C para o helper de cópia e descarta o volume dele antes de a origem voltar. Se a própria checagem do marcador não conseguir rodar, o `wt up` para com erro e não mexe no volume. Um serviço em `mode = "database"` nunca para a origem: ele tira um dump consistente de cada banco com o stack rodando.

O SQLite não para nada: `sqlite3 .backup` tira uma cópia consistente mesmo com a app usando o arquivo. Sem o CLI `sqlite3`, o `wt` copia o arquivo e o `-wal`/`-shm`. Cada arquivo é copiado uma vez só; apague o da worktree para copiar de novo.

### `app.copy`

Copia do checkout principal o que ainda não existe na worktree, e nunca sobrescreve: um arquivo criado ou alterado dentro da worktree sobrevive aos re-runs. No APFS a cópia é um clonefile, então um diretório grande não custa disco até alguém escrever nele. O caso típico são os blobs do Active Storage em `storage/`, para os quais o banco clonado aponta.

### `app.refresh`

Como `app.copy`, mas um arquivo que mudou no checkout principal substitui a cópia da worktree a cada `wt up`. Serve para arquivos não versionados que você edita no principal e quer que todas as worktrees acompanhem, como definições de agentes e skills ignoradas pelo git. Um arquivo que só a worktree tem fica como está, e um idêntico não é tocado. Um caminho não pode estar em `copy` e em `refresh` ao mesmo tempo.

### `[docker]`

Para um repo que já tem ambientes de worktree feitos por outra ferramenta: o `wt` os assume em vez de subir um segundo banco ao lado de cada um.

- `legacy_names = true` chama o clone do Postgres de `<project>-wt-<slug>` e o volume dele de `<project>-wt-<slug>-db`. MySQL e Redis mantêm o serviço no nome.
- `slug_label` é uma label extra que o `up` grava com o slug em todo container e volume. `down` e `ls` a aceitam como prova de posse, junto com `wt.project` e `wt.slug`, então os ambientes que a outra ferramenta marcou com ela aparecem no `ls` e podem ser removidos. O nome ainda precisa estar no namespace `<project>-wt-`.

`wt up` num ambiente existente reaproveita o container e o volume, e a porta publicada vale mais que o arquivo de estado.

### Hooks

Cada hook é uma lista de argumentos (ou uma tabela, abaixo), executada direto, sem shell, na raiz da worktree, ou em `hooks.dir` ou no `dir` do próprio hook (abaixo). Eles rodam em ordem, e o primeiro que falhar interrompe o `wt up`.

```toml
[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

Sem shell, não há pipes, `||`, globs nem `$VAR`. Para isso, aponte para um script do repo (`["bin/setup"]`) ou chame o shell explicitamente (`["sh", "-c", "…"]`).

Num monorepo, `dir` faz os hooks rodarem numa subpasta da worktree em vez da raiz. Um hook pode sobrescrevê-lo com a forma de tabela `{ run = [...], dir = "..." }`:

```toml
[hooks]
dir = "apps/platform"
setup = [
  ["bundle", "install"],
  { run = ["bun", "install"], dir = "." },   # o workspace do bun fica na raiz
]
after_services = [["bin/rails", "db:migrate"]]
```

`dir` é opcional na forma de tabela: `{ run = [...] }` sozinho roda em `hooks.dir` (a raiz, se não estiver definido). Tabelas `[[hooks.setup]]` também funcionam. `dir` precisa ser relativo e ficar dentro da worktree, symlinks incluídos. Ele é usado ao pé da letra: `~` e `$VAR` não são expandidos, e `..` é resolvido como texto antes de qualquer symlink, então `apps/current/../shared` é `apps/shared` mesmo quando `apps/current` é um symlink.

Um `dir` vazio, absoluto ou que escapa com `..` é recusado quando o `.wt.toml` é carregado, antes de o `wt up` criar qualquer coisa. Se o `dir` existe é conferido logo antes do próprio hook rodar, então um hook anterior pode criá-lo; antes do primeiro hook, o `wt up` avisa sobre qualquer `dir` seguinte que ainda não existe. O `dir` do primeiro hook de `after_services` é conferido assim que o `setup` de todos os apps escolhidos termina, antes de os serviços subirem, então só um hook de `setup` pode criá-lo. Um `dir` que não existe, não é um diretório ou aponta para fora da worktree interrompe o `wt up` nesse ponto, depois que a worktree já existe. O erro mostra o arquivo de config que o `wt` leu; corrija-o (ou o checkout) e rode `wt up` de novo. Os hooks rodam com `PWD` apontando para o seu `dir` com os symlinks resolvidos, e `WT_PATH` é sempre a raiz da worktree.

Gerenciadores de versão que usam shims (asdf, shims do mise) leem o `.tool-versions` ou o `mise.toml` do `dir` do hook e dos diretórios acima, então já escolhem as versões certas. Um que é ativado pelo shell (`mise activate`, direnv) não: o hook herda o `PATH` e as outras variáveis montadas para o diretório onde você digitou `wt up`. Envolva o comando para ele resolver no `dir` do hook, por exemplo `["mise", "exec", "--", "bundle", "install"]` ou `["direnv", "exec", ".", "bundle", "install"]`. O `mise exec` confia na config que carrega, e a confiança dada no checkout principal vale também para as worktrees dele (a menos que o modo paranoid do mise esteja ligado). O direnv autoriza cada caminho separadamente, então o `.envrc` de uma worktree nova fica bloqueado até um hook como `["direnv", "allow", "."]` rodar antes.

Os hooks recebem no ambiente, do próprio app: `WT_SLUG`, `WT_BRANCH`, `WT_PATH`, `WT_MAIN_ROOT`, `WT_APP` (o nome do app, vazio no app padrão), `WT_APP_DIR` (a pasta dele), `WT_APP_PORT` (a porta web dele), `WT_APP_PORT_<NOME>` de cada app do `.wt.toml` para o qual a worktree tem porta web (`WT_APP_PORT_DEFAULT`, `WT_APP_PORT_COA_API`; um app que nunca subiu não tem) e `WT_POSTGRES_PORT`/`WT_MYSQL_PORT`/`WT_REDIS_PORT` (só dos serviços configurados do próprio app). Em `mode = "database"`, recebem também `WT_POSTGRES_DATABASE`/`WT_MYSQL_DATABASE` (o nome da cópia primária) e `WT_POSTGRES_DATABASES`/`WT_MYSQL_DATABASES` (`origem=alvo,origem=alvo`).

Os hooks `before_down` deixam um projeto limpar o que o app dele criou fora dos serviços que o `wt` gerencia, como um banco por worktree num servidor compartilhado. O `wt down` roda esses hooks depois da confirmação (e da pergunta sobre o branch), antes de remover qualquer cópia, container, volume ou o checkout, também com `--keep-checkout`. Cada app que o `wt up` subiu roda os seus (o app padrão conta quando o estado registra a porta web, os serviços ou as cópias dele, ou quando nenhum outro app subiu; um app padrão sem nada disso, numa worktree em que outro app subiu, é pulado), primeiro o app padrão e depois os outros na ordem do config, no checkout e com as mesmas regras de `dir`. Eles recebem as variáveis acima, montadas a partir do arquivo de estado, com uma diferença: `WT_<SVC>_DATABASE(S)` listam todas as cópias que o estado guarda, inclusive as de um serviço que saiu do config, já que o `down` também remove essas; uma que o estado não tem fica sem valor, e as chaves do env file não são exportadas (leia o arquivo, como o app faz). Um hook que falha para o `down` sem remover nada e mostra o comando; com `--force`, o `down` mostra um aviso e remove o resto mesmo assim; os hooks seguintes do app que falhou são pulados, e os dos outros apps rodam. Eles não rodam quando o `down` recusa antes da confirmação ou não tem nada a remover, e são pulados com um aviso quando o checkout já não existe. Um hook deve escrever fora do checkout ou em caminhos que o git ignora: arquivos não rastreados que ele deixa num checkout que vai sair contam como trabalho não commitado e fazem o `down` parar sem remover nada. Escreva hooks idempotentes: se o `down` falhar depois deles, o próximo `down` roda de novo.

```toml
[hooks]
before_down = [["sh", "-c", ". ./.env && bin/drop-test-databases \"$DB_TEST_NAME\""]]
```

### Vários apps num repo

Num monorepo, as seções `[app]`, `[services.*]` e `[hooks]` do topo descrevem o **app padrão**, exatamente como num repo de um app só. Cada tabela `[apps.<nome>]` acrescenta outro app à mesma worktree, com o próprio arquivo de env, caminhos de copy e refresh, serviços, porta web e hooks. Um `.wt.toml` sem `[apps.*]` é uma config de um app só.

Uma config de um app só funciona como antes, exceto que agora os caminhos são conferidos em todo app, inclusive no padrão. Uma config que carregava no wt 0.4 passa a não carregar, em `wt up`, `wt ls` e `wt down` do mesmo jeito, quando:

- `env_file`, um caminho de `copy` ou `refresh`, ou uma entrada de `sqlite.files` é vazio, absoluto ou sai da worktree com `..`;
- `copy` e `refresh` se sobrepõem depois de normalizados (`./storage` é `storage`, e `.` cobre tudo);
- `refresh` cobre o arquivo de env, o `.envrc` ou os arquivos SQLite do próprio app, que o `refresh` trocaria pela cópia do checkout principal a cada execução;
- duas saídas usam o mesmo caminho, como `env_file = ".envrc"` num app que escreve um `.envrc`.

([`examples/monorepo.wt.toml`](examples/monorepo.wt.toml))

```toml
# O app padrão: apps/platform.
[app]
env_file = "apps/platform/.env"

[services.postgres]
database = "platform_development"

[hooks]
dir = "apps/platform"
setup = [["bundle", "install"], { run = ["bun", "install"], dir = "." }]

# Outro app, com o próprio projeto do compose.
[apps.coa-api]
dir = "apps/coa-api"            # obrigatório: a pasta do app na worktree

[apps.coa-api.app]
port_env = "COA_API_PORT"
port_range = [8001, 8099]

[apps.coa-api.services.postgres]
source = "coa-api-postgres-1"
database = "coa_references"

[apps.coa-api.hooks]
setup = [["uv", "sync"]]
```

- `dir` define os padrões do app: `env_file` é `<dir>/.env`, os hooks rodam em `<dir>` e o `.envrc` dele vai em `<dir>`. Caminhos que você escreve (`env_file`, `copy`, `refresh`, `sqlite.files`, `hooks.dir`) continuam relativos à raiz da worktree.
- As tabelas de um app aceitam as mesmas chaves das do topo, menos `project`, `root`, `[docker]` e `[apps]`, que descrevem a worktree inteira. Cada serviço Postgres, MySQL e Redis dele precisa definir `source`: o padrão do compose (`<project>-<tipo>-1`) é o container do app padrão.
- O nome de um app usa letras minúsculas e dígitos, com hífens simples entre eles, no máximo 30 caracteres; `default` é reservado.
- O `.wt.toml` é recusado quando dois apps escreveriam o mesmo arquivo de env, `.envrc` ou arquivo SQLite; quando o `copy` ou o `refresh` de um app se sobrepõe ao de outro, ou cobre o arquivo de env, o `.envrc` ou os arquivos SQLite de outro app; quando dois apps usam a mesma origem em modos diferentes; e quando dois apps copiam da mesma origem em `mode = "database"` sem nomear os bancos (`database` ou `databases`), ou os dois nomeiam o mesmo banco (uma worktree tem uma cópia de cada banco de origem; no MySQL, nomes que diferem só em maiúsculas e minúsculas contam como o mesmo).

`wt up <branch>` sobe só o app padrão e avisa quais apps deixou de fora. `wt up <branch> --app coa-api` sobe o coa-api (repita `--app` para mais, `default` é o app do topo), e `--all` sobe todos. O checkout é compartilhado, então a primeira execução o cria, seja qual for o app. A execução de um app só mexe nos containers, volumes, cópias, arquivo de env, `.envrc`, arquivos copiados e hooks dele, e mantém no estado as portas e cópias dos outros apps. Os hooks de `setup` de cada app escolhido rodam na ordem da config (o padrão primeiro), depois todos os serviços sobem, depois os hooks de `after_services`. Um passo da raiz como `bun install` vai no `setup` de cada app que precisa dele. O `dir` de um app precisa ser uma pasta no branch: um arquivo, um symlink ou um submódulo ali é recusado antes de o checkout ser criado. Rode um `wt up` por vez em cada worktree: dois ao mesmo tempo podem salvar o estado um sem o app do outro.

Os containers de um app extra se chamam `<project>-wt-<slug>.<app>-<tipo>` e os volumes `<project>-wt-<slug>.<app>-<tipo>-data`, todos com a label `wt.app=<app>`; as cópias de banco dele são `wt_<project>_<slug>__<app>__<origem>`. Os nomes do app padrão não mudam, e `legacy_names` vale só para ele. O `wt ls` mostra uma linha por app da worktree (uma coluna `APP`, `-` no app padrão), cada uma com a própria porta web, portas dos serviços, status e disco. O `wt down` remove a worktree inteira: todo container e volume com a label do slug dela e toda cópia de banco que o arquivo de estado lista, seja de qual app for.

As tabelas `[apps.*]` são conferidas pelo `wt up`, `wt ls` e `wt down`, então uma inválida trava os três. O wt 0.4 e anteriores recusam `[apps.*]` por completo.

## Exemplos

**Rails com Postgres, `mode = "container"` (o padrão)** ([`examples/rails-postgres.wt.toml`](examples/rails-postgres.wt.toml)): cada worktree ganha o próprio container Postgres, clonado do container do compose. Postgres no compose e Active Storage em disco.

```toml
[app]
copy = ["storage"]

[services.postgres]

[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Rails com Postgres, `mode = "database"`** ([`examples/rails-postgres-database.wt.toml`](examples/rails-postgres-database.wt.toml)): sem container por worktree; cada uma ganha bancos lógicos próprios dentro do Postgres do compose.

```toml
[app]
copy = ["storage"]

[services.postgres]
mode = "database"
databases = ["myapp_development", "myapp_cache"]
env = {
  DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database}",
  CACHE_DATABASE_URL = "postgres://app:app@127.0.0.1:{port}/{database:myapp_cache}",
}

[hooks]
setup = [["bundle", "install"], ["bun", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Rails 8 com SQLite:** sem Docker.

```toml
[app]
copy = ["storage"]

[services.sqlite]
files = ["storage/development.sqlite3"]

[hooks]
setup = [["bundle", "install"]]
after_services = [["bin/rails", "db:prepare"]]
```

**Node com MySQL e Redis:** a app lê `DATABASE_URL`, e o cache começa vazio.

```toml
[services.mysql]
env = { DATABASE_URL = "mysql://root:root@127.0.0.1:{port}/app" }

[services.redis]
clone = false

[hooks]
setup = [["pnpm", "install"]]
after_services = [["pnpm", "prisma", "migrate", "deploy"]]
```

## O que fica onde

| O quê | Onde |
|---|---|
| Worktree | `<root>/<slug>` (padrão `~/.herdr/worktrees/<project>/<slug>`) |
| Containers | `<project>-wt-<slug>-<tipo>` (num app extra: `<project>-wt-<slug>.<app>-<tipo>`, também com a label `wt.app`), com as labels `wt.project`, `wt.slug`, `wt.service` (e `slug_label`, se definida). Helpers temporários de cópia e de checagem também levam `wt.helper`; o `ls` não os conta e o `down` remove os que tiverem ficado para trás |
| Volumes | `<project>-wt-<slug>-<tipo>-data` (num app extra: `<project>-wt-<slug>.<app>-<tipo>-data`), com as mesmas labels |
| Bancos copiados (`mode = "database"`) | `wt_<project>_<slug>__<origem>` (num app extra: `wt_<project>_<slug>__<app>__<origem>`), dentro da instância de origem, provados pelo comentário / `__wt_meta` e registrados no estado |
| Portas | `~/.local/state/wt/<project>/<slug>.toml` (respeita `XDG_STATE_HOME`) |

Com `docker.legacy_names`, o Postgres é `<project>-wt-<slug>` e o volume dele `<project>-wt-<slug>-db`.

As portas ficam fora do checkout para não aparecerem no `git status`. Esse arquivo é o que um re-run reaproveita e o que impede duas worktrees, criadas com os servidores parados, de receberem a mesma porta web. O mesmo arquivo lista as cópias de banco da worktree, então o `wt up` e o `wt down` se recusam a rodar enquanto ele não puder ser lido, em vez de reescrevê-lo ou apagá-lo: corrija ou remova o arquivo. O `wt ls` avisa e segue.

## Integrações

**Herdr.** Com `workspace = "herdr"` (o padrão é `git`), se o `herdr` estiver instalado e o servidor responder, o `wt up` cria a worktree por ele. O `wt down` remove a worktree pelo Herdr sempre que ele a tem aberta, qualquer que seja o `workspace`, fechando o workspace dela. O `root` padrão é `~/.herdr/worktrees/<project>`, qualquer que seja o `workspace`, então trocar de ou para o Herdr mantém as worktrees existentes onde estão. `WT_NO_HERDR=1` força o git puro, e `WT_TRUST_REPOSITORY=1` repassa `--trust-repository` ao Herdr.

**Herdr app.** Com `workspace = "herdr-app"`, o `wt` cria a worktree com git puro e, se a janela do app desktop do Herdr estiver aberta, abre um space com o nome do slug na pasta da worktree, sem tirar o foco. O `wt down` fecha esse space por último, depois do checkout e do passo da branch (nunca com `--keep-checkout`), porque fechá-lo encerra os terminais dele (inclusive este, se você rodar `wt down` de dentro do space). O `wt down` procura o space pela pasta, qualquer que seja o `workspace` atual, então mudar a opção depois do `wt up` não deixa um space para trás. O app não tem comandos de worktree, então nada mais muda; sem janela aberta, o `wt` pula o space em silêncio. O `up` só mexe no Herdr ou no app quando `workspace` pede; `workspace = "git"` e `WT_NO_HERDR=1` não impedem o `wt down` de procurar um space do app.

**direnv.** O `.envrc` exporta só a porta web, porque muitos servidores (o `bin/rails server` e o `bin/dev`, por exemplo) leem `PORT` do ambiente antes de carregar o `.env`. O `wt` roda `direnv allow` a cada reescrita. Ele não exporta a porta do banco de propósito: um shell que deu `source .envrc` à mão continuaria com ela ao voltar para o checkout principal, apontando-o para o banco da worktree.

**Sessões no navegador.** Cookies ignoram a porta, então duas worktrees em `localhost` compartilham a sessão e uma desloga a outra. Abra cada uma no seu subdomínio: `http://feat-x.localhost:3001`.

## Atualizando para a 0.6

Antes da 0.6, o `wt` usava o Herdr sempre que o servidor respondia. Agora o padrão é `workspace = "git"`; adicione `workspace = "herdr"` para manter o comportamento antigo. A 0.6.0 punha as worktrees do `herdr-app` em `~/.herdr-app/worktrees/<project>`; desde a 0.6.1 todo `workspace` usa `~/.herdr/worktrees/<project>`, então defina `root` como `~/.herdr-app/worktrees/` seguido do nome do seu projeto (`<project>` não é expandido), ou mova essas worktrees com `git worktree move`. Até lá o `wt down` não encontra o checkout antigo. O `wt down` ainda remove a worktree pelo Herdr quando ele a tem aberta, qualquer que seja o `workspace`.

## Variáveis de ambiente

| Variável | Efeito |
|---|---|
| `WT_CONFIG` | caminho explícito do `.wt.toml` |
| `WT_NO_HERDR=1` | usa `git worktree` mesmo com `workspace = "herdr"`, e impede o `wt down` de consultar o Herdr (não afeta o `herdr-app`) |
| `WT_TRUST_REPOSITORY=1` | passa `--trust-repository` ao `herdr worktree create` |
| `WT_YES=1` | `wt down` sem confirmação; o branch é mantido |
| `XDG_CONFIG_HOME`, `XDG_STATE_HOME` | onde ficam o config fora do repo e o registro de portas |

## Desenvolvimento

```bash
cargo test                          # testes unitários
cargo clippy --all-targets -- -D warnings
tests/e2e.sh                        # ciclo completo contra um compose descartável (Postgres + MySQL + Redis + SQLite), nos dois modos
```

## Licença

[MIT](LICENSE)
