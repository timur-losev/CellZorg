# Mustache templates: the behaviour of Elasticsearch's template engine

Method: **black-box**. Elasticsearch 9.6.0 renders search templates and
ingest templates with an embedded Mustache library whose source is not in
this repository's mirror. Its behaviour was observed on the 9.6.0 reference
node, through:
- the ingest `set` processor with `media_type: text/plain` (`probes/mprobe*.py`,
  outputs `probes/mprobe*-es.txt`);
- `POST /_render/template` (`probes/rprobe*.sh`, outputs `probes/rprobe*-es.txt`).

Elasticsearch's own side of templating (the media-type encoders, the section
functions `toJson`, `join` and `url`, the name binding, `detect_missing_params`,
the output size limit, the request and response formats) is in the
triple-licensed `modules/lang-mustache` sources. It is ported directly
(`crates/es-rest/src/mustache_es.rs`, `search_template.rs`) and not repeated
here, except where a probe shows how the two parts meet.

The engine written from this spec is `crates/es-rest/src/mustache.rs`.
Its unit tests replay the examples below.

---

## 1. Tags

| Tag | Meaning |
|---|---|
| `{{name}}` | variable, escaped by the encoder |
| `{{{name}}}`, `{{&name}}` | variable, written as it is |
| `{{#name}}…{{/name}}` | section |
| `{{^name}}…{{/name}}` | inverted section |
| `{{$name}}…{{/name}}` | block: its content renders in place |
| `{{! … }}` | comment |
| `{{% … }}` | pragma: renders nothing (`{{%x}}y` → `y`) |
| `{{=<% %>=}}` | delimiter change |
| `{{>name}}` | partial: compile error `Cannot expand 'name' because partial templates are not supported` (Elasticsearch's factory) |
| `{{<name}}…{{/name}}` | parent template: compile error `Template name not found`, its cause a `mustache_not_found_exception` |
| `{{?name}}…{{/name}}` | renders its content once without pushing a scope: `{{?l}}x{{/l}}` gives `x` for a list and for an empty list. **Not modelled**: refused as not supported |

Names:
- The content between the delimiters is trimmed. The first character of
  the trimmed content is the sigil, and the rest is trimmed again:
  `{{ #t }}x{{ / t }}` and `{{# join}}…{{/ join}}` work.
- A close tag must repeat the open tag's name exactly, after trimming:
  `{{#toJson}}m{{/toJSON}}` is a mismatch.
- `{{a b}}` names `a b`, which is missing, so it renders nothing.

Triple braces:
- With the `{{ }}` delimiters, `{{{` starts a name that runs to the first
  `}}`, and a `}` must follow. `{{{s}}}}` renders `str}`.
- Between other delimiters, content starting with `{` is unescaped, and the
  braces are its first and last characters: `{{=<% %>=}}<%{s}%>` →
  `str`; `<%{s%>` names the empty string, a runtime error (§5).
- With a one-character closing delimiter, `{{=| |=}}|{s}|` fails to compile.
  The error is a `general_script_exception` `Failed to compile inline script
  [<source>] using lang [mustache]`, caused by
  `string_index_out_of_bounds_exception` `Index 1 out of bounds for length 1`.

Delimiter tags:
- The content runs from `=` to `=` followed by the closing delimiter, so
  `{{={{ }}=}}` works.
- It must hold exactly two whitespace-separated delimiters:
  `{{= <% %> =}}` and `{{=<%  %>=}}` work.
- Otherwise the template does not compile: `Invalid delimiter string: <spec>
  @[file:line]` (`{{=a=}}`, `{{=<% %> x=}}`).
- A delimiter tag whose `=}}` never comes takes the rest of the template:
  `{{=<% %>}}<%s%>` renders nothing.

A tag left open at the end of the template:
- If a sigil starts it, it runs to the end of the template: `{{&s` renders
  `str`, and `{{#s` fails to close.
- Otherwise it is `Improperly closed variable @[file:line]` (`{{s`, `{{s}`,
  and `<%s` between other delimiters).

## 2. Lines and white space

Sections do not follow the manual's "standalone line" rule. The observed
behaviour is described by this model:

- Each section body is read as a level of its own, and so is the template.
- A level keeps pending text and three flags:
  - `only_ws`: the text read on the current line is only spaces, tabs and
    CRs, tags not counted;
  - `iterable`: the current line holds a section tag;
  - `sol`: start of line.
- A level starts with `only_ws` true and `sol` true. `iterable` starts
  false for the template and true for a section body, whose first line is
  the line of its open tag.
- **Newline:**
  - The newline, with a CR just before it, is kept unless both `iterable`
    and `only_ws` hold.
  - Then the pending text is kept.
  - Then `iterable` = false, `only_ws` = true and `sol` = true.
- **Variable tag:** the pending text is kept, then `sol` = false.
- **Section, inverted section or block open tag:**
  - `sol` becomes `sol && only_ws`, and the body is read as a new level
    starting with that `sol`.
  - Afterwards, the pending text from before the tag is dropped if
    `only_ws` holds and the body spanned at least one line. Otherwise it is
    kept.
  - Then `iterable` = (the body spanned at least one line).
- **Close tag:** the pending text is dropped if `sol && only_ws`, and kept
  otherwise.
- **Comment, pragma and delimiter tags:** no effect; text continues around
  them.

Examples (sections over true values; `<s>` is a variable):

| Template | Output |
|---|---|
| `x\n{{#t}}\ny\n{{/t}}\nz` | `x\ny\nz` |
| ` {{#t}} \nA\n {{/t}} \n` | ` A\n ` |
| `a {{#t}}\nb{{/t}}` | `a b` |
| `{{#t}}x\n{{/t}}` | `x\n` |
| `{{#t}}  \t\n{{/t}}` | `  \t` |
| `{{#t}}\n\n{{/t}}` | `\n` |
| `{{#t}}\r{{/t}}` | (empty) |
| `{{#t}}\nA{{/t}}\n` | `A` |
| `{{#t}}A{{/t}} \nB` | `A \nB` |
| `{{^f}} \n{{/f}}` | ` ` |
| `x\n  {{! c }}  \nz` | `x\n    \nz` |
| `a\r\n{{#t}}\r\nb\r\n{{/t}}\r\n` | `a\r\nb\r\n` |
| `{{#t}}  {{/t}}` | (empty) |
| `x{{#t}}  {{/t}}` | `x  ` |
| `{{#t}} {{s}} {{/t}}` | ` str ` |
| `a\n  {{#t}}\n  b\n  {{/t}}\n  c` | `a\n  b\n  c` |
| `  {{#t}}b{{/t}}\n` | `  b\n` |
| `  {{#t}}\nb{{/t}}  \nc` | `b  c` |
| `\t{{#t}}\t\nx\n\t{{/t}}\t\ny` | `\tx\n\ty` |
| `{{#t}}x{{/t}}\n{{#t}}y{{/t}}\n` | `x\ny\n` |
| `{{s}} {{#t}}\nx\n{{/t}}\n` | `strx\n` |
| `{{=<% %>=}}\n<%s%>` | `\nstr` |

## 3. Values

The model is a map: the request's `params` in a search template, or the
ingest document. Names resolve as Elasticsearch's object handler says
(`CustomObjectHandler`). What the engine adds:

- **Sections:** `false`, `null`, a missing name, an empty list and the
  empty string `""` render nothing.
  - Everything else renders: `0`, `0.0`, `" "`, `"0"`, `"false"`, `{}`.
  - A list renders once per item, each item pushed as the current scope,
    null items included (`{{#ln}}A{{/ln}}` over `[1,null,3]` → `AAA`).
  - Any other value renders once, pushed as the scope.
  - An inverted section renders where a section would not.
- **Lookup** runs from the innermost scope outwards; a scope that is not a
  map holds no names. Inside `{{#lm}}` over `[{k:1},{k:2}]`, `{{s}}` still
  finds the root's `s`.
- **`.`** is the innermost scope that is not null:
  - `{{#l}}[{{.}}]{{/l}}` over `[1,null,"z"]` with params `{l: …}` renders
    `[1][{l=[1, null, z]}][z]`;
  - `{{.}}` at the top of a search template renders the params map
    (`{x=1}`).
  - In an ingest template, `{{.}}` that reaches the document's root map
    fails (§5). As a section name, `.` there is simply truthy
    (`{{#ln}}{{^.}}N{{/.}}{{/ln}}` → empty).
- **Names starting with `-`** (`-first`, `-last`, `-index`) are ordinary
  names, so they are missing.
- **Writing** uses the object handler's stringify:
  - a list as the map of its indices (`{0=a, 1=b}`);
  - a map as Java's `HashMap.toString`, in its iteration order
    (`{aa=6, a=4, k1=3, k2=2, Z=5, k10=1}`);
  - numbers as the Java objects JSON parsing yields: `1.0`,
    `12345678901234567890`, `-0` → `0`, `1e400` → `Infinity`.
- **`join`** writes its items with `String.valueOf`, with no coercion:
  `[[1, 2], [3]]` joins as `[1, 2],[3]`.

## 4. Functions

Sections named `toJson`, `join`, `join delimiter='…'` or `url` (the first,
second and fourth case-insensitively) are Elasticsearch's functions. As
observed:

- **`toJson` and `join`** read the section's single code as a variable name.
  - Text is taken as it stands, so `{{#toJson}}  m  {{/toJson}}` names
    `  m  `. The newline after the open tag is gone by §2:
    `{{#toJson}}\nm{{/toJson}}` names `m`.
  - A tag as that code names nothing:
    - `toJson` renders nothing;
    - `join` renders the section's code, so `{{#join}}{{l}}{{/join}}` →
      `{0=a, 1=b, 2=c}`.
  - No code, or more than one, fails to compile:
    `Mustache function [toJson] must contain one and only one identifier`
    (`join` likewise).
- **`join`** over a value that is not a list renders the section's text:
  `{{#join}}m{{/join}}` → `m`.
- **`url`** renders its codes with the encoder (JSON-escaping in a search
  template), then URL-encodes the result:
  - `{{#url}}{{x}}{{/url}}` with `x = a"b` → `a%5C%22b`;
  - `é~!*'()` → `%C3%A9%7E%21*%27%28%29`.

## 5. Errors

**Compile errors** become a `script_exception`:
- The reason is the engine's message.
- It carries `script_stack: []`, `script: <source>` and `lang: mustache`.
- Its cause is a `mustache_exception` with the same message.
- In ingest, the processor's metadata is added.

| Template | Message |
|---|---|
| `{{s` / `a\n{{s\nb` | `Improperly closed variable @[query-template:1]` / `…:2]` |
| `{{{s}}x` | `Improperly closed variable: s in query-template:1@6 @[query-template:1]` |
| `ab{{{s}}x` | `…: s in query-template:1@8 …` |
| `a\nb{{{s}}x` | `…: s in query-template:2@7 @[query-template:2]` |
| `{{{s}` / `{{{s` | `…: s} in query-template:1@4 …` / `…: s in query-template:1@4 …` |
| `{{#s}}x`, `{{#s}}\n\nx` | `Failed to close 's' tag @[query-template:1]` (the open tag's line) |
| `{{#t}}\n\n{{/u}}` | `Mismatched start/end tags: t != u in query-template:3 @[query-template:3]` (the close tag's line) |
| `\n\n{{/s}}` | `Mismatched start/end tags: null != s in query-template:3 @[query-template:3]` |
| `{{}}` | `Empty mustache @[query-template:1]` |

The `@N` of a triple tag is the column the reader reached on the tag's
line: just past `}}`, or the end of the input less a trailing `}`.

**Runtime errors** become a `general_script_exception`:
- The reason is `Error running com.github.mustachejava.codes.DefaultMustache@<identity
  hash>`.
- Its cause is the engine's `mustache_exception`.

| Template | Cause chain |
|---|---|
| `{{ }}`, `{{&}}`, `{{.s}}` (a name that is, or starts with, an empty part) | `Failed to get value for <name> @[query-template:1]` ← `Index 0 out of bounds for length 0 @[query-template:1]` ← `string_index_out_of_bounds_exception` `Index 0 out of bounds for length 0` |
| `{{#}}x{{/}}` | `Index 0 out of bounds for length 0 @[query-template:1]` ← `string_index_out_of_bounds_exception` |
| `{{.}}` reaching an ingest document's root | `Failed to get value for . @[query-template:1]` ← `unsupported_operation_exception` with a null reason |
| `{{#join}}ln{{/join}}` over `[1,null,3]` | `Function failure @[query-template:1]` ← `null_pointer_exception` `Cannot invoke "Object.toString()" because "object" is null` |

A stored template is compiled under its id. A compile failure that is not
the engine's own is then named `Failed to compile stored script [id] using
lang [mustache]`.

## 6. The render API (probed)

- **`template_output`** is the rendered source as it is, spacing included.
  Only its first JSON value is parsed as a search source; what follows that
  value is never read: `{"query":{"match_all":{}}} trailing` renders as given.
- **Empty or whitespace-only output** fails with `parsing_exception`
  `Expected [START_OBJECT] but found [null]`, line 1, col 0.
- **A string as the output** (`"str"`) fails with `Expected
  [START_OBJECT] but found [VALUE_STRING]`, line 1, col 1.
- **Validation:** `Validation Failed: 1: template is missing;2: template's
  script type is missing;`. A `source` of `""` is missing; `"   "` is not.
- **`id` and `source`:** the later of the two in the body wins. A path `id`
  wins over both.
- **`project_routing`** is accepted and ignored by the render API. The
  search API refuses it without cross-project search.
- **URL parameters:** the render API reads none, so `?explain=true` and
  `?size=3` are unrecognized parameters.
- **`options`** is an unknown field of the request body.
