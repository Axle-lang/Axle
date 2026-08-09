# Axle MCP Server — reste de la spécification

> **Spec d'origine** : 19 juin 2026. **Élagage** : 9 août 2026 — ce qui est construit
> a été retiré ; le contrat de ce qui tourne est le code (`crates/6-tools/axle_mcp/`)
> plus les descriptions d'outils que le serveur publie, pas cette spec.

Le serveur existe et couvre le cœur du plan : les familles `health`, `sandbox`,
`compile` et `ir` tournent, sous des noms plats (`axle_hir` plutôt que `ir.hir`).
Ce fichier ne garde que ce qui n'est pas construit, et les axiomes qui n'ont pas
encore de mécanisme.

---

## Ce qui gouverne, et ce qui le garde aujourd'hui

Les axiomes de la spec ne sont pas tous devenus du code. Deux le sont :

- **A3 — honnêteté de la toolchain.** C'est la partie qui compte le plus et elle est
  livrée : `error_model.rs` classe chaque échec en `TOOLCHAIN` / `DOMAIN` / `TOOL`,
  avec le `blame` qui va avec. Un `cargo` cassé ou une stdlib périmée ne peut plus
  être présenté à l'agent comme « ton code Axle est faux » — c'est ce qui lui évite
  vingt tours à déboguer du code juste.
- **A4 — bornes dures.** `exec.rs` plafonne la sortie (256 KiB) et impose un timeout
  par défaut ; le bac à sable vit sous le répertoire temporaire de l'OS et aucune
  écriture n'en sort.

Deux ne le sont pas, et c'est là que le reste du travail se trouve.

## 1. A2 — l'empreinte déterministe, et tout ce qui en dépend

L'enveloppe publie `verdict`, `summary` et `truncated` ; elle ne publie **pas** de
`fingerprint`. Sans empreinte stable de `(entrée normalisée + version du compilateur)`,
trois choses annoncées restent impossibles :

- **Le garde anti-boucle** (`flow.guard`) : détecter qu'un agent réémet le même appel
  à l'identique suppose de pouvoir dire que c'est le même appel.
- **Le cache adressé par contenu** : la clé, c'est l'empreinte. Et sa règle
  d'invalidation est la vraie valeur — `compiler_version = hash(binaire + métadonnée
  stdlib)`, de sorte qu'un rebuild du compilateur périme le cache. Sans elle, un cache
  servirait du vieil IR après un changement de passe, ce qui est pire que pas de cache.
- **L'écriture conditionnelle** (`expect_fingerprint`) sur les outils mutants.

Note : le dépôt a depuis un mécanisme voisin et éprouvé côté stdlib — le stamp de
contenu `STDLIB_SOURCE_FINGERPRINT` vérifié au démarrage du CLI. La brique existe,
elle n'est pas câblée dans l'enveloppe MCP.

## 2. Les paramètres de lecture communs

`budget` existe sur quelques outils. `format` (`summary` / `full`), `select`
(projection de champs), `cursor` (pagination déterministe) et `depth` (résolution des
références) ne sont pas implémentés. C'est le levier direct de l'axiome A1 — répondre
un verdict d'abord, les données seulement si on les demande — et sans `select`, un
outil d'introspection rend soit trop, soit pas assez.

## 3. Les familles non construites

Aucun de ces outils n'existe. Ils sont gardés pour l'intention, pas pour le détail
d'API — celui-ci se re-décidera au moment de construire, contre le tree d'alors.

| Famille | Intention | Remarque de 2026-08 |
|---|---|---|
| `search.*` | recherche distillée (texte, définition, références, « où est-ce géré », codes d'erreur) | le gain visé est réel : remplacer le grep à l'aveugle. `search.def`/`refs` doivent proxifier `axle_lsp`, pas le réimplémenter |
| `api.*` | découverte de la surface stdlib (recherche, signature, doc) | `axle_doc` génère déjà la référence stdlib depuis les `.axle` — c'est la source à interroger |
| `docs.*` | lecture des specs `.claude/docs` avec profondeur de référence | la lecture (`read(depth)`, `link_graph`) est le morceau utile ; `write`/`delete` sont à re-décider |
| `roadmap.*` / `changelog.*` | planification et journal codifiés | **prémisse à revoir** : le ledger vivant est `.claude/roadmap/remaining.md` et le changelog est une porte de release (CLAUDE.md § Releasing), tous deux écrits en prose argumentée. Un outil qui les édite mécaniquement produirait des entrées sans le pourquoi, qui est précisément ce qui leur donne leur valeur |
| `flow.*` | anti-boucle, mémoire de session, checkpoints | dépend de A2 (§1). `flow.guard` est le seul dont l'absence coûte quelque chose aujourd'hui |
| `test.*` | lancer tests / watchdogs / différentiel O0-vs-O3 | `test.differential` recoupe le harness fuzz `fuzz_roundtrip_source` inscrit au ledger — à faire une fois, pas deux |

## 4. Le pré-requis jamais posé

La spec ouvrait sur `axle --format=json` (diagnostics et `--emit` en JSON) comme
condition de fiabilité de tout le reste. Il n'existe pas : le serveur travaille
aujourd'hui sur la sortie textuelle. Tant que c'est le cas, chaque outil
d'introspection re-parse du texte destiné à un humain — le contraire de ce que
« ne pas re-parser » voulait dire, et la première chose à poser si les familles `ir.*`
avancées (`hir_query`, `pass_snapshot`, `diff`) sont un jour construites.

## 5. Ce qu'il ne faut toujours pas faire

- Ne pas faire matcher le MCP sur des types `axle_hir` internes — passer par une
  sortie stable du compilateur.
- Ne pas réimplémenter goto/refs — proxifier `axle_lsp`.
- Ne pas exposer d'outil non borné.
- Ne pas confondre `ok` (l'outil a tourné) et `verdict` (le résultat métier).
