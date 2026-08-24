# `axle_doccheck` — le watchdog des arbres de documentation

`tools/watchdogs/check_*.sh` garde le code. Rien ne gardait les docs, alors
qu'elles portent des affirmations qui pourrissent exactement comme du code :
une page cite `crates/2-sema/axle_sema/src/hir_builder/passes/mod.rs:296`, le
fichier est scindé, et la citation désigne désormais une ligne vide — sans que
rien ne rougisse. C'est cette porte-là.

```bash
cargo run -p axle_doccheck             # les trois checks, sortie non nulle si cassé
cargo run -p axle_doccheck -- --full   # + maillage + couverture
cargo run -p axle_doccheck -- --json   # pour la CI
```

## Ce qu'il vérifie

| Check | Question | Domaine fermé qui la rend décidable |
|---|---|---|
| `dead-link` | le lien atterrit-il ? | le système de fichiers |
| `dead-anchor` | `page.md#titre` existe-t-il ? | les titres de la page visée |
| `dead-line-ref` | `fichier.rs:120` a-t-il 120 lignes ? | la longueur du fichier |
| `dead-path` | ce chemin backtické existe-t-il ? | les racines `crates/ tools/ tests/ docs/ web/ .claude/ .github/` |
| `unknown-symbol` | ce nom existe-t-il ? | `E0xxx`, `CONV-XXX`, `check_*.sh`, `axle_*`, `Hir*Kind::Variant` |

Et deux lectures de santé, qui **mesurent** sans faire échouer :

- `--mesh` — pages inatteignables depuis l'index, orphelines, culs-de-sac,
  profondeur, et les hubs (là où une erreur se propage le plus loin).
- `--coverage` — quelle part des entités énumérables du compilateur (codes
  d'erreur, passes, variantes HIR, crates, watchdogs, modules stdlib) est
  nommée quelque part dans `.claude/docs/`.

## Les deux décisions de conception

**Le code n'est pas de la prose.** Le scanner de liens tourne sur la page
*blanchie* de ses blocs et de ses spans de code. Sur le texte brut il signale
les expressions Axle `i32[100](42)` et `i8[N](v)` — deux vraies lignes de
`.claude/docs` — comme des liens vers `42` et `v`. Ces dix fantômes étaient
toute la population de « liens cassés » d'un arbre qui n'en a aucun. Blanchir
plutôt que supprimer garde les offsets, donc les numéros de ligne restent
exacts dans les deux vues.

**Seuls les domaines fermés sont vérifiés.** Un nom n'est contrôlé que si
l'ensemble des noms de sa forme est énumérable depuis les sources : les codes
`E0xxx` viennent du catalogue, les watchdogs du répertoire, les crates des
manifestes. Une fonction Rust backtickée, elle, appartient à un ensemble
ouvert — et 87 % des spans backtickés du dépôt sont de la prose anglaise
ordinaire. Un scanner qui les contrôlerait produirait un bruit tel que la porte
finirait suffixée d'un `|| true`. Le silence de cet outil veut dire quelque
chose parce qu'il refuse de deviner.

## Les exceptions

`tools/doccheck.toml`. Une entrée par constat tu, chacune avec son `why` — et
une entrée qui ne fait plus rien taire est signalée **périmée** et fait échouer
le run. Sans ce dernier point, le fichier d'exceptions devient en six mois la
liste que personne n'ose plus toucher, ce qui est la façon dont un gardien
meurt.

## Les gardes

`tests/fixtures.rs` fait tourner chaque check sur une arborescence qu'il
**doit rejeter** et une qu'il **doit accepter**. Une porte jamais vue échouer
n'est pas une porte : `check_no_burst_builder.sh` a rapporté OK au-dessus de 68
violations pendant des mois. Les fixtures sont ce qui distingue « ce check n'a
rien trouvé » de « ce check ne cherche rien ».
