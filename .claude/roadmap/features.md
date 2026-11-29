# Features ✨

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Capacités langage / stdlib nouvelles. §3 (native→Axle) et §15 (chantiers audit) sont les gros chantiers stratégiques.*

---

## Index

| id | titre | sévérité | catégorie |
|---|---|---|---|
| `§77` | Pas de surcharge d'opérateurs | 🔴 | Surface du langage — types, syntaxe, ergonomie |
| `§78` | Un enum à payload ne peut pas en porter un autre | 🔴 | Surface du langage — types, syntaxe, ergonomie |
| `§38` | Un champ `static` est une constante, pas encore du stockage mutable | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§70` | `ptr<T>` n'est pas un type de première classe | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§71` | Aucun bloc ne porte de valeur, donc `unsafe` n'est pas une expression | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§72` | Un appel `extern "C"` n'est pas une opération unsafe | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§79` | Pas de visibilité de répertoire ni de port | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§0.07` | Narrowing casts — what the proof does not reach yet | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§83` | Un champ typé trait ne porte pas de propriété | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§84` | Modernisation des enums : ce qui bloque encore | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§253` | Aucun paramètre par défaut | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§112` | Un motif de `match` ne couvre ni un tuple ni un littéral flottant | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§5.11` | Trait / generics surface — residual edges | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§5.12` | Overload resolution — no ambiguity detection | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§866` | D2 « A+ » : ce qui reste après `extends`, `impl Trait for X` et `E::from` | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§867` | Aucune copie ni croissance de `T[]` générique : chaque conteneur la refait à la main, élément par élément | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§868` | Un générique valide pour une valeur est refusé (E0513) quand on l'instancie avec une classe | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§869` | `if` n'est pas une expression (D11, décidé) | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§872` | Numériques sûrs : finir le lot, `+ - *` reste bouclant | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§870` | `Trait::m(s)` consomme un struct | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§73` | Aucune assertion à la compilation | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§29` | `&param` ne compte pas comme une mutation pour E0281 | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§21.8` | `T \| null` sur un type valeur **possédant une ressource** | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§4.1` | Des handles dans une classe utilisateur : tag ou génération d'abord | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§251` | Aucun label de boucle | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§252` | Un mot réservé est réservé partout, et le diagnostic ne le dit pas | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§3.5` | Lambdas — the captures that are still refused | — | Surface du langage — types, syntaxe, ergonomie |
| `§5.6` | Match exhaustiveness beyond `bool` | — | Surface du langage — types, syntaxe, ergonomie |
| `§5.7` | Loose-numeric `Return` / `CallArgument` (design discussion) | — | Surface du langage — types, syntaxe, ergonomie |
| `§15.5` | Syntax coherence sweep — résidu | — | Surface du langage — types, syntaxe, ergonomie |
| `§27` | La confidentialité des champs s'arrête au seuil du stdlib | — | Surface du langage — types, syntaxe, ergonomie |
| `§28` | Un littéral de struct initialise un champ que le site ne voit pas | — | Surface du langage — types, syntaxe, ergonomie |
| `§230` | La boucle `for … of` n'exprime pas ce que `while` couvre encore | — | Surface du langage — types, syntaxe, ergonomie |
| `§292` | Aucune constante associée à un type | — | Surface du langage — types, syntaxe, ergonomie |
| `§293` | `mut` sur un paramètre porte deux sens | — | Surface du langage — types, syntaxe, ergonomie |
| `§297` | `drop()` nomme le destructeur par le mot de Rust pour « libérer » | — | Surface du langage — types, syntaxe, ergonomie |
| `§302` | Ergonomie de surface : les propositions de la seconde revue | — | Surface du langage — types, syntaxe, ergonomie |
| `§497` | Aucun `assert` d'exécution, et la seule primitive d'abandon dur est un `extern "C"` du module `ffi/` | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§498` | `dyn Trait` est un marqueur qui ne change rien au dispatch | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§499` | Aucune politique de rupture, et rien ne mesure ce que les ruptures cassent | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§507` | Un agrégat n'a qu'un propriétaire : pas de copie implicite, `own` pour transférer, `share` pour partager | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§508` | Trois optimisations dépendent du programme entier, donc changent sans que la ligne change | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§509` | Un getter qui renvoie un champ possédé fuit l'objet entier, sans diagnostic | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§510` | Le contrôle bas niveau s'arrête à `extern "C"` | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§511` | La concurrence expose deux points d'entrée pour un thread, et un `join` qui jette sur le chemin heureux | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§512` | La même intention a plusieurs formes d'appel dans la stdlib | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§513` | `type X = Y` crée un type distinct, pas un alias | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§582` | `==` compare le contenu : nombres mixtes exacts, tuples et `T[N]` restent à faire | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§583` | `Path` ne sait pas lister un dossier | 🟠 | Bibliothèque standard et migration natif → Axle |
| `§611` | `copy` ne duplique ni une valeur de fonction, ni un `Weak<T>`, ni un struct nullable | 🟢 | Mémoire et propriété |
| `§483` | Un motif de `match` refuse un `struct` valeur alors que la classe marche | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§484` | Surface mémoire : ce qui reste après `share` / `unshare` / `new T[n]` | — | Surface du langage — types, syntaxe, ergonomie |
| `§485` | Range types, analyse numérique et itération multidimensionnelle | — | Surface du langage — types, syntaxe, ergonomie |
| `§487` | Une classe atteignable par deux threads seulement via une globale garde un refcount non atomique | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§488` | Une tâche qui se parque en tenant un verrou n'est vue par personne | 🟡 | Surface du langage — types, syntaxe, ergonomie |
| `§486` | Un cycle de références fortes `Shared<T>` n'est pas détecté | 🟠 | Surface du langage — types, syntaxe, ergonomie |
| `§263` | L'échec doit voyager dans le flot de valeurs, plus dans un état par thread | 🟠 | Exceptions et erreurs |
| `§6.12` | LLVM-EH stricte (re-open when inkwell exposes funclets) | — | Exceptions et erreurs |
| `§15.1` | Exception capture `!` postfix + `Result<T, E>` / `Option<T>` | — | Exceptions et erreurs |
| `§257` | Un wrap d'exception perd la cause, et rien ne convertit à la propagation | — | Exceptions et erreurs |
| `§301` | Les familles d'erreurs « proches du bug » exigent une déclaration | — | Exceptions et erreurs |
| `§117` | Une lecture ou une écriture de fichier bloquante tient le porteur | 🟠 | Concurrence, async et entrées/sorties |
| `§130` | Un `Thread` qu'on ne joint pas garde sa place de registre pour toujours | 🟠 | Concurrence, async et entrées/sorties |
| `§89` | Des flux fichiers asynchrones (`readAsync` / `writeAsync`) | 🟡 | Concurrence, async et entrées/sorties |
| `§86` | `axle_mutex_destroy` n'a pas de producteur | 🟢 | Concurrence, async et entrées/sorties |
| `§139` | Le pool d'offload plafonne : au-delà, les orthographes bloquantes s'y mettent en file | 🟢 | Concurrence, async et entrées/sorties |
| `§5.13` | Les flux socket sont des handles, et n'ont pas besoin de l'être | — | Concurrence, async et entrées/sorties |
| `§5.9` | Async — remaining ergonomic & cooperative work | — | Concurrence, async et entrées/sorties |
| `§15.4` | Async follow-ups — reactor, scheduler, lifted gates | — | Concurrence, async et entrées/sorties |
| `§3.1` | Why it matters | — | Bibliothèque standard et migration natif → Axle |
| `§3.2` | What blocks pure-Axle collections (LANGUAGE features) | — | Bibliothèque standard et migration natif → Axle |
| `§3.3` | Migration state — what is pure Axle, what stays native | — | Bibliothèque standard et migration natif → Axle |
| `§3.4` | Mid-term enabler: `axle_runtime::syscall` layer | — | Bibliothèque standard et migration natif → Axle |
| `§3.7` | Pure-Axle (regular/heap) stdlib classes | — | Bibliothèque standard et migration natif → Axle |
| `§11.2` | Stdlib modules outstanding | — | Bibliothèque standard et migration natif → Axle |
| `§20` | Entiers non signés — surface stdlib manquante | — | Bibliothèque standard et migration natif → Axle |
| `§15.6` | Stdlib Rust→Axle migration — detailed plan | — | Bibliothèque standard et migration natif → Axle |
| `§298` | `@upsert` : cinq rôles publics pour une sonde d'idiome | — | Bibliothèque standard et migration natif → Axle |
| `§299` | La nomenclature des modules du stdlib : bégaiement et fourre-tout | — | Bibliothèque standard et migration natif → Axle |
| `§300` | `Thread` absent du prélude | — | Bibliothèque standard et migration natif → Axle |
| `§5.10` | Field reclaim still flow-insensitive | 🟢 | Mémoire et propriété |
| `§127` | L'entrée du programme : la conception est arrêtée, rien n'est construit | 🟠 | Projet, CLI, modules et point d'entrée |
| `§254` | Aucune découverte automatique des modules | 🟢 | Projet, CLI, modules et point d'entrée |
| `§861` | Deux modules d'un même crate ne peuvent pas déclarer le même nom de type | 🟢 | Projet, CLI, modules et point d'entrée |
| `§19` | Multi-crate / workspaces — follow-ups | — | Projet, CLI, modules et point d'entrée |
| `§24` | Aucune orthographe CLI pour éteindre une feature | — | Projet, CLI, modules et point d'entrée |
| `§232` | Moteur d'annotations unifié (`axle_attr`) — conception non construite, jamais prise | — | Projet, CLI, modules et point d'entrée |
| `§8` | SIMD — follow-ups | — | SIMD |
| `§847` | Une chaîne garde tel quel un échappement inconnu, et `${` ne s'écrit pas littéralement | 🟢 | Surface du langage — types, syntaxe, ergonomie |
| `§852` | Affecter une valeur non nulle ne rend pas la variable non nulle (`n = 7;`, `n ??= 7;`) | 🟢 | Surface du langage — types, syntaxe, ergonomie |

---

## Surface du langage — types, syntaxe, ergonomie

Ce que le langage ne sait pas encore exprimer, ou exprime mal : des constructions absentes, des règles à deux sens, des défauts surprenants. Chaque entrée dit ce que le parseur ou sema refuse aujourd'hui, avec quel diagnostic.

### §867 — Aucune copie ni croissance de `T[]` générique : chaque conteneur la refait à la main, élément par élément 🟡

```axle
fn grow(mut self) : void {
    let bigger : T[] = new T[(self.room * 2) as i64];
    for (i of 0..self.used) { bigger[i as i64] = self.items[i as i64]; }
    self.items = bigger;
}
```

**Aujourd'hui** : rien ne copie une plage d'un `T[]` dans un autre, ni ne l'agrandit. La stdlib n'a que
`bytesCopy` (octets) et `libc_memcpy` sur un `ptr`. ludax compte une vingtaine de boucles de croissance
dans son moteur et 145 dans ses programmes, plus une croissance refaite par propriétaire
(`image_assets.axle`, `scene_assets.axle`, `vfs.axle`, `voxel/world/store.axle`, `region.axle`,
`stardrift/sim/pool.axle`…) ; `vec.axle:183-186` note qu'aucun `memcpy` n'est possible pour un `T[]`
générique.

**Cible** : une copie de plage et une croissance sur `T[]`, conscientes de la propriété des éléments
(un `memcpy` pour des données simples, un transfert pour des chaînes, des objets ou des `Shared<T>`,
sans double libération ni fuite), décidées en sema par le type d'élément comme `drop_insertion`
décide déjà la libération d'un tableau. La forme exacte (méthode sur `T[]`, fonction de la stdlib) est
à proposer : c'est une surface nouvelle.
**Où** : `crates/5-stdlib/axle_stdlib/axle/core/`, `hir_passes/memory/drop_insertion/elements/`.
**Garde** : un sample par famille d'élément (nombre, struct simple, `string`, objet, `Shared<T>`) qui
grandit plusieurs fois, équilibré en `-O 0`.
**Taille** : M. **Sévérité** : 🟡 (du code dupliqué et des copies lentes, pas de mauvais binaire).

### §868 — Un générique valide pour une valeur est refusé (E0513) quand on l'instancie avec une classe 🟢

```axle
class Vec<T> {
    items : T[];
    pub fn getOr(self, i : i32, fallback : T) : T {
        if (i < 0 || i >= self.used) { return fallback; }   // E0513 pour Vec<Node>
        return self.items[i as i64];                          // accepté
    }
}
```

**Repro** : `new Vec<Node>()` puis un appel à `getOr` → E0513 « Borrowed reference 'fallback' may not
escape its owner ». `Vec<i32>` compile. Signalé par ludax (`Vec<LuxCache>`, handbook
`render/12-lux-layers.md:144`).

**Pourquoi** : rendre un paramètre emprunté est refusé pour un objet (une référence de seconde classe
ne sort pas de l'appel) ; le générique n'est vérifié qu'à l'instanciation, donc l'auteur de la
bibliothèque ne voit l'erreur que chez l'utilisateur, sur une ligne qu'il n'a pas écrite. Rendre un
élément du tableau (`self.items[i]`) passe, lui.
**Piste** : la règle reste ; le message nomme l'instanciation (`Vec<Node>`) et propose les formes qui
marchent pour tout `T` (`get(i) : T | null` puis `??` chez l'appelant). À plus long terme, vérifier un
corps générique contre ses bornes à la déclaration.
**Garde** : un `compile_fail` qui exige le nom de l'instanciation dans le message.
**Sévérité** : 🟢.

### §866 — D2 « A+ » : ce qui reste après `extends`, `impl Trait for X` et `E::from` 🟠

Décidé le 2026-11-26 (fiche `2026-11-23-syntax-review-v0.23.md`, section D2). Construits :
`extends` et `:` = implémente, `enum E as T`, `impl Trait for X` au niveau du module avec la règle
d'orphelin (E0800) et des méthodes ordinaires, `E::from(raw) : E | null`, l'appel qualifié
`Trait::m(v)` et E0785 au point d'appel, `fn Trait::m` dans un corps de type (E0801, E0802), `dyn`
retiré.

```axle
impl Source<i32> for i64 { … }             // trait générique
@derive(Eq) struct P { … }                 // conformité `: Eq` déclarée
geo::Shape::v(c)                           // appel qualifié par module
```

**Aujourd'hui** : un trait générique est refusé à un bloc `impl` (E0780) ; `@derive` génère les
méthodes sans ajouter le trait à la liste `:`, et une borne accepte encore une conformité
structurelle ; un trait est nommé par son seul nom dans `Trait::m(v)` (pas `geo::Shape::m(v)`), et
`fn geo::Shape::v` est rapproché du trait par son dernier segment, donc deux traits `Shape` de deux
crates implémentés par une même classe ne se distinguent pas. Un membre `fn Shape::v` d'une
instance de classe générique n'est retrouvé que si le nom de la fonction commence par celui du type
(`trait_named_member`), ce qu'aucun sample ne vérifie.

**Cible, par lots** :
1. `@derive` déclare la conformité qu'il implémente ; puis suppression de la conformité
   structurelle, **après mesure** de ce qui s'en sert (stdlib, protocole de `for … of`, collections,
   ludax, smalt) ; E0601 gagne le conseil `: Trait`.
2. Traits génériques dans `impl … for` (E0780 tombe), et chemin de module complet dans
   `geo::Shape::m(v)` comme dans `fn geo::Shape::v`.
3. Phase 2 : un trait local pour une classe d'un autre crate (table de dispatch à côté de la vtable),
   E0784 tombe pour elle.
4. Migration par `axle fix` (§865).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_impl.rs`,
`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/bounds.rs` (`satisfies`,
`graft_structural_impl`), `crates/1-frontend/axle_parser/src/declarations/derive/`,
`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_qualified.rs`,
`crates/0-base/axle_hir/src/program/query/trait_slot.rs`.
**Docs** : `.claude/docs/language/traits-and-generics.md`, `classes-and-structs.md`, le tour.
**Garde** : `impl … for` d'un trait générique, une borne sans conformité écrite refusée, deux
`Shape` de deux crates servis par une classe.
**Taille** : L. **Dépendances** : §860, §865.

### §869 — `if` n'est pas une expression (D11, décidé) 🟡

Décidé le 2026-11-27 : D11 de la fiche `2026-11-23-syntax-review-v0.23.md`. Le ternaire `?:`
(`ExpressionKind::Ternary`) est la seule forme conditionnelle qui rend une valeur, et l'utilisateur
ne veut pas de cette syntaxe.

```axle
let level = if (lum > 0.5) { 7 } else { 3 };   // E0001 / parse aujourd'hui
let level = lum > 0.5 ? 7 : 3;                 // seule forme acceptée
```

**Cible** : `if` expression, un bloc rend sa dernière expression (comme un bras de `match` en bloc
le fait déjà), puis retrait du ternaire avec un hint, migré par `axle fix` (§865).
**Où** : `crates/0-base/axle_ast/src/statement.rs`, `crates/0-base/axle_ast/src/expression/mod.rs`
(`Ternary`), `crates/1-frontend/axle_parser/src/expressions/infix.rs`,
`crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/mod.rs` (le bloc qui rend déjà).
**Garde** : un `compile_pass` qui lie un `if` à un `let`, un `compile_fail` pour un `if` sans
`else` en position de valeur.
**Taille** : M.

### §870 — `Trait::m(s)` consomme un struct 🟢

L'appel qualifié met un struct dans une boîte du trait, et la boîte prend la valeur : le struct est
consommé alors qu'un appel de méthode le lit.

```axle
let tile = Tile { side: 2 };
let a = Shape::v(tile);
let b = Score::v(tile);   // E0501 : `tile` consommé par un argument `own`
```

**Cible** : un appel qualifié sur une valeur appelle le corps du type directement, comme
`bound_dispatch` le fait pour une borne, sans boîte.
**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_qualified.rs`.
**Garde** : deux appels qualifiés sur le même struct dans un `compile_pass`.
**Taille** : S.

### §77. Pas de surcharge d'opérateurs 🔴

Aucun mot-clé `operator` dans le lexer ni le parser, et aucune trace de la
question dans `.claude/docs/` ni dans le CHANGELOG — ni refus argumenté, ni plan.
Un `Vec3` reste en méthodes nommées.

**Ce qui le bloque** : `§5.12` — la résolution de surcharge **ne détecte aucune
ambiguïté**. Livrer la surcharge par-dessus rend des appels silencieusement mal
résolus, ce qui est strictement pire que l'absence. Fermer `§5.12` est le
préalable, quelle que soit la forme retenue (par trait, cohérent avec la
conformance structurelle déjà en place ; ou membre `operator +` réservé aux
`struct` valeur, périmètre minimal et opt-in).

**Où** : `crates/1-frontend/axle_lexer` (aucun mot-clé `operator`),
`crates/2-sema/axle_sema/src/hir_builder/expr/binary/arith.rs` (`check`, refus des
opérandes non numériques), `crates/2-sema/axle_sema/src/error/msg/arith.rs`
(`arithmetic_non_numeric`).
**Docs** : aucune page de `.claude/docs/` ne traite le sujet (ni refus, ni plan).
**Repro** : deux valeurs d'une classe utilisateur `a + b` → `arithmetic_non_numeric`
(E0001) ; aucun chemin de surcharge n'est tenté.
**Ce qui bloque** : `§5.12` (la résolution de surcharge ne détecte aucune
ambiguïté) ; fermer `§5.12` est le préalable, quelle que soit la forme retenue.
**Garde** : un `compile_fail` sur `a + b` entre deux classes utilisateur, à garder
tant que la surcharge n'est pas livrée.
**Taille** : L (syntaxe, résolution, lowering des appels d'opérateur).
**Sévérité** : 🔴 (une écriture naturelle est refusée sans chemin d'intention).
**Dépendances** : `§5.12`.

### §78. Un enum à payload ne peut pas en porter un autre 🔴

`enum_payload_unsupported` est un **E0001**
(`crates/2-sema/axle_sema/src/error/msg/flow.rs`) : « a scalar, a payload-free
`enum`, `string`, owning object, `Shared`/`Weak` reference, or dynamic array
payload is supported … a tuple, vector, or payload-bearing `enum` is not ».

**Ce qui le bloque** : la représentation. L'union étiquetée est **inline**,
dimensionnée à la plus grande variante (`.claude/docs/memory/README.md`) — un
payload récursif n'a donc pas de taille. Trois issues, et deux d'entre elles
touchent une promesse du modèle mémoire : indirection pour le cas imbriqué (met
un `malloc` là où le modèle promet une union inline) ; rester refusé mais le dire
mieux (un code dédié qui nomme le dimensionnement inline et le contournement
`Shared<Inner>`, déjà admis en payload) ; union inline récursive avec plafond de
profondeur (garde la propriété « jamais de tas », coûte une analyse de taille et
un diagnostic de récursion).

**Où** : `crates/2-sema/axle_sema/src/hir_checks/types/enum_payload.rs` (refus),
`crates/2-sema/axle_sema/src/error/msg/flow.rs` (`enum_payload_unsupported`, E0001),
`crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs` (`enum_body`,
union inline dimensionnée à la plus grande variante).
**Docs** : `.claude/docs/codegen/types/type-mapping.md` (« Enum representation »),
`.claude/docs/memory/README.md`, `docs/src/language/enums.md` (« Data-carrying variants »).
**Repro** : `enum Inner { A(i32) }` puis `enum Outer { B(Inner) }` → E0001
`enum_payload_unsupported` (la variante à payload-enum n'est pas admise).
**Ce qui bloque** : la représentation — une union inline ne peut pas se contenir
elle-même. Choix : indirection (contredit la promesse « union inline »),
diagnostic mieux nommé (contournement `Shared<Inner>`), ou union inline récursive
bornée (analyse de taille et diagnostic de récursion).
**Garde** : le `compile_fail` sur `Outer { B(Inner) }` doit rester rouge tant que la
représentation n'est pas choisie ; > **À reconfirmer :** aucun sample de `tests/samples/` ne couvre ce refus (recherche
par motif, non exhaustive) ; à ajouter si absent.
**Taille** : M (diagnostic nommé) à L (union récursive).
**Sévérité** : 🔴 (refus sans diagnostic de l'intention ; seul `Shared<Inner>` contourne).
**Dépendances** : aucune.

### §38 — Un champ `static` est une constante, pas encore du stockage mutable 🟡

`static MAX : i32 = 42;` dans une classe est enregistré comme `HirGlobal` sous
la clé `Class::MAX` et lu par `Class::MAX`. Un `HirGlobal` est **matérialisé au
site d'usage** (`expr/leaves/globals.rs`), donc le champ est une constante de
classe : `Class::MAX = 7` n'a pas de forme.

Ce qu'il manque pour la mutabilité, mesuré et non estimé :

1. `HirGlobal` gagne `mutable: bool`. `false` garde le chemin actuel exact, donc
   les `const` globaux et les `static readonly` ne bougent pas.
2. `HirLValue` gagne `Global(GlobalId)` — il n'a aucune variante pour écrire
   dans un global. **Coût réel : 4 sites d'exhaustivité**, tous dans `axle_hir`
   (`query/local_collect.rs`, `visitor/visit.rs`, `visitor/visit_mut.rs`, plus
   l'import). Les 42 fichiers qui mentionnent `HirLValue` ont déjà un bras
   naturel ; seuls ces quatre doivent trancher.
3. Codegen : définir le global adressable (`get_or_create_internal_global`), la
   lecture devient un load, `HirLValue::Global` donne l'adresse au store.

**Et le piège, qui n'est visible qu'en le cherchant.** `licm::invariance`'s
`ExternalCheck` (`operands_all_external`) a un bras `_ => {}` : une lecture de
global y passe pour **invariante**. Avec un global mutable, LICM hisserait
`Class::counter` hors d'une boucle qui l'écrit — un miscompile silencieux, en IR
valide. CSE pose la même question. La règle sûre est qu'une lecture de global
*mutable* n'est jamais invariante ni CSE-able : ça ne coûte qu'une optimisation
sur une construction rare, et ça ne peut pas être faux.

**Second risque à vérifier avant de poser le codegen** :
`get_or_create_internal_global` rend un global **par module**. À `-O ≥ 1` avec
plusieurs unités de codegen, le site qui lit et celui qui écrit adresseraient
deux mémoires, en IR valide et sans diagnostic. À contrôler sur `--emit=llvm`
d'un programme à deux unités ; si le risque est réel, la linkage doit être
externe avec un nom mangled par classe.

**Concurrence** : aucune synchronisation ne sera insérée — sémantique JS.
`synchronized` est l'outil, et ce serait le seul état mutable partagé du langage,
dans un modèle bâti sur le propriétaire unique. Ça se dit dans la doc au même
endroit que la fonctionnalité.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/passes/class_statics.rs`
(enregistrement), `crates/3-codegen/axle_codegen/src/hir_codegen/expr/leaves/globals.rs`
(matérialisation), `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs`
(`ExternalCheck`, bras `_ => {}` ligne 289), `crates/0-base/axle_hir/src/program/model/type_def.rs`
(`HirGlobal`).
**Docs** : `.claude/docs/language/` (la page des classes et des statiques) ; `.claude/docs/codegen/`
pour la matérialisation des globaux.
**Repro** : `class C { static MAX : i32 = 42; }` puis `C::MAX = 7;` : aucune forme
d'écriture n'existe dans le HIR (`HirLValue` n'a pas de variante `Global`).
**Ce qui bloque** : l'ajout de `mutable` sur `HirGlobal`, de `HirLValue::Global`
(quatre sites d'exhaustivité dans `axle_hir`) et du stockage adressable côté
codegen ; la règle LICM/CSE (une lecture de global mutable n'est jamais
invariante) doit entrer avec le stockage, pas après.
**Garde** : un `compile_pass` qui écrit puis relit `C::MAX` et un `compile_fail`
qui garde `static readonly` en écriture refusée ; un test LICM rouge sans la
règle « global mutable non invariant ».
**Taille** : M.
**Sévérité** : 🟡 (le langage ne peut pas exprimer un compteur de classe).
**Dépendances** : aucune hors §3.2 pour l'écriture dans un bloc de queue, non requise ici.

---

### §70. `ptr<T>` n'est pas un type de première classe 🟡

Deux manques, un seul type, et ils se tiennent.

- **Pas d'auto-déréférencement.** `HirType::peel_class_id`
  (`crates/0-base/axle_hir/src/ty/peel.rs`) s'arrête à `HirType::Ptr` — son test
  `test_peel_class_id_stops_at_a_pointer` le dit — et `resolve_field_or_error`
  (`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs`) l'appelle,
  donc `p.champ` est un **E0016**. `(*p).champ` est obligatoire. Côté écriture,
  `field_access_lvalue` (`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs`)
  gate déjà `unsafe` (E0707) puis échoue sur le même peel.
- **Pas de `p + n`.** `p[i]` est livré (`HirType::peel_indexable` peel
  `Ptr(Some(inner))`, lecture **et** écriture) ; produire un pointeur décalé à
  stocker ou à passer ne l'est pas — `hir_builder/expr/binary/arith.rs` n'a aucun
  bras `HirType::Ptr`, donc **E0001**.

**Ce qui le bloque** : deux décisions non prises, pas du code manquant.

1. *`p.champ` est-il du sucre pour `(*p).champ` ?* Le peel suffit techniquement,
   et le gate E0707 existant couvre déjà l'écriture. Mais accepter le sucre
   retire la propriété « tout déréférencement est visible » — qui n'est écrite
   nulle part aujourd'hui (`.claude/docs/memory/philosophy.md` parle du gate
   `unsafe`, pas de la visibilité de l'étoile). Le sucre est admissible **à
   condition d'écrire** que c'est le `unsafe` qui rend le déréférencement
   visible, pas l'astérisque.
2. *Quelle arithmétique ?* `p + n` mis à l'échelle de `sizeof(T)` fait que deux
   opérandes entiers voisins n'ont plus la même unité ; `p.offset(n)` /
   `p.byteOffset(n)` mettent l'unité dans le nom sans nouvelle grammaire.

**Et la question que les deux traînent** : un `ptr<T>` est **opaque** aux passes
de preuve (`relational`, `bounds`). Chaque octet adressé par arithmétique de
pointeur sort du domaine prouvé, donc élargir la surface pointeur rétrécit ce
que le compilateur sait. À répondre avant de poser la syntaxe, pas après.

**Où** : `crates/0-base/axle_hir/src/ty/peel.rs` (`peel_class_id`),
`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs`
(`resolve_field_or_error`), `crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs`
(`field_access_lvalue`, gate E0707), `crates/2-sema/axle_sema/src/hir_builder/expr/binary/arith.rs`
(aucun bras `HirType::Ptr`).
**Docs** : `.claude/docs/memory/philosophy.md` (« Raw pointers are confined »),
`.claude/docs/sema/checks/unsafe-gate.md`.
**Repro** : `let p : ptr<i32> = …; p.champ` → E0016 ; `p + 1` → E0001.
**Ce qui bloque** : deux décisions de langage non prises (sucre `p.champ` pour
`(*p).champ` ; forme de l'arithmétique, `p.offset(n)` / `p.byteOffset(n)` plutôt
qu'un `+`), et la question de l'opacité aux passes de preuve (`relational`,
`bounds`) à trancher avant la syntaxe.
**Garde** : un `compile_fail` pour `p + 1` (E0001 aujourd'hui) et un test de
`peel_class_id` (`test_peel_class_id_stops_at_a_pointer`) qui doit changer avec la
décision.
**Taille** : M (décision d'abord, puis sema + codegen).
**Sévérité** : 🟡.
**Dépendances** : aucune.

### §71. Aucun bloc ne porte de valeur, donc `unsafe` n'est pas une expression 🟡

`Token::Unsafe` n'est traité que dans `parse_statement`
(`crates/1-frontend/axle_parser/src/statements/mod.rs`) → `StatementKind::Unsafe`,
donc `let h = unsafe { … };` est un *unexpected 'unsafe' in expression position*.
Et il n'y a pas non plus d'`unsafe fn` : aucun `is_unsafe` dans `axle_ast` ni
dans `axle_parser`, `unsafe_depth` est strictement porté par
`StatementKind::Unsafe` via `LowerCtx::with_unsafe`
(`.claude/docs/sema/checks/unsafe-gate.md`).

La cause est commune avec l'absence d'`if`-expression : **la grammaire n'a aucun
bloc porteur de valeur**. Le ternaire (`ExpressionKind::Ternary`) couvre le cas
scalaire et existe depuis longtemps ; ce qui manque est un bloc dont la queue est
la valeur.

**Ce qui le bloque** : l'ownership de la valeur de queue. Un bloc-expression
oblige `drop_insertion` à savoir qu'un *tail-store* transfère la propriété —
c'est le trou déjà nommé « value-position block tail store » de `§3.2`, et c'est
lui le chantier, pas le parser. Le périmètre se décide avec : `unsafe` seul est
étroit et laisse une asymétrie de grammaire à expliquer pour toujours ; `if` /
`match` / `unsafe` ensemble est cohérent et touche l'insertion de destructeurs.

**Où** : `crates/1-frontend/axle_parser/src/statements/mod.rs` (`Token::Unsafe`,
seul point d'entrée), `crates/1-frontend/axle_parser/src/parser/recovery.rs`
(jeu de synchronisation).
**Docs** : `.claude/docs/sema/checks/unsafe-gate.md` ; `.claude/docs/language/`
pour la grammaire des blocs.
**Repro** : `let h = unsafe { 1 };` → « unexpected 'unsafe' in expression position ».
**Ce qui bloque** : la propriété de la valeur de queue (`drop_insertion` doit
savoir qu'un tail-store transfère la propriété), donc le chantier de §3.2, plus
le parser lui-même.
**Garde** : un `compile_pass` `let h = unsafe { … };` une fois la grammaire
ouverte, et un `compile_fail` sur la même forme tant qu'elle est refusée.
**Taille** : L (grammaire et insertion de destructeurs).
**Sévérité** : 🟡.
**Dépendances** : §3.2 (tail-store), à traiter avec un bloc `if` / `match` valeur.

### §72. Un appel `extern "C"` n'est pas une opération unsafe 🟡

`extern "C" fn abs(...)` appelé hors `unsafe` compile : aucun gate dans
`hir_builder/expr/dispatch/calls/path/free_function.rs`.
`.claude/docs/memory/philosophy.md` énumère ce qui est gaté — déréférencement de
`ptr<T>`, cast `i64 ↔ ptr<T>` — et l'appel étranger n'y est pas. C'est un
**silence, pas une décision**.

Et une page le contredit frontalement :
`.claude/docs/language/interop-and-crates.md` affirme que la surface pointeur
brut « stays confined and grep-exhaustive ». Un appel `extern "C"` non gaté rend
cette phrase fausse, et c'est elle que cite le badge « unsafe : OS edge only ».

**Ce qui le bloque** : gater l'appel étranger est une rupture sur **tout** le
corpus `.axle`, stdlib comprise, qui appelle libc partout — donc une migration
et un avertissement d'abord, pas un flip. Trois issues, à trancher comme une
seule question : (a) modèle Rust complet, `unsafe fn` oblige l'appelant et tout
appel étranger est unsafe, la promesse redevient vraie ; (b) `unsafe fn` comme
simple marqueur de corps, sans obligation à l'appel — retire des niveaux
d'indentation, laisse le modèle percé ; (c) statu quo, mais on **écrit** dans
`philosophy.md` que l'appel étranger est délibérément hors gate.

Corollaire à ne pas confondre avec un bug : `unsafe_depth` vit sur `FunctionCtx`
et ne se propage pas aux appelants — c'est documenté et voulu
(`.claude/docs/sema/checks/unsafe-gate.md`).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/path/free_function.rs`
(aucun gate sur l'appel étranger), `crates/5-stdlib/axle_stdlib/axle/ffi/README.md`
(surface libc/libm documentée).
**Docs** : `.claude/docs/memory/philosophy.md` (liste des opérations gatées),
`.claude/docs/language/interop-and-crates.md` (« stays confined and grep-exhaustive »),
`.claude/docs/sema/checks/unsafe-gate.md`.
**Repro** : `extern "C" fn abs(x : i32) : i32;` puis `abs(-1);` hors `unsafe` compile.
**Ce qui bloque** : gater l'appel étranger casse tout le corpus `.axle`, la stdlib
comprise ; il faut une migration et un avertissement avant le basculement.
Décision à trancher : (a) `unsafe fn` avec obligation à l'appel, (b) `unsafe fn`
comme marqueur de corps seul, (c) statu quo écrit dans `philosophy.md`.
**Garde** : un `compile_fail` sur l'appel hors `unsafe` une fois la décision prise ;
en attendant, la page `philosophy.md` doit dire le choix retenu.
**Taille** : M (décision puis migration de la stdlib).
**Sévérité** : 🟡 (la promesse « OS edge only » est fausse telle quelle).
**Dépendances** : aucune.

### §79. Pas de visibilité de répertoire ni de port 🟡

Aucune orthographe `pub(dir)` / `pub(port)` : la règle « aucun fichier portable
ne nomme un port » est tenue par un script de bibliothèque, pas par le
compilateur.

**Ce qui le bloque** : ce n'est pas un ajout, c'est un **revirement**.
`.claude/docs/overview/ports.md` place explicitement l'invariant côté
bibliothèque, avec son argument. Le rouvrir demande d'écrire pourquoi cette
position change, pas seulement d'ajouter une syntaxe. L'issue intermédiaire — un
`axle ports --check` qui vérifie la propriété sans nouvelle syntaxe de
visibilité — ne contredit rien et se livre seule.

**Où** : `crates/6-tools/axle_cli/src/commands/ports.rs` (sous-commande `ports`),
`crates/6-tools/axle_cli/tests/integration/ports.rs` (règle R4 : fichier portable
ombré par un port).
**Docs** : `.claude/docs/overview/ports.md` (« What the rule does not do »),
`docs/src/getting-started/projects.md` (« Code that differs by operating system »).
**Repro** : un fichier `src/platform/sys_name.axle` et un port `win32` au même
chemin → rejet R4 (test `test_a_portable_module_shadowed_by_a_port_is_rejected`).
**Ce qui bloque** : la position de conception (l'invariant est côté bibliothèque,
`ports.md`) ; le revirement doit être argumenté avant la syntaxe. Aucune
sous-commande `--check` n'est trouvée dans `axle_cli` (recherche `ports --check`
vide).
**Garde** : le test R4 ci-dessus (rouge si la règle est retirée) ; un
`axle ports --check` livré aurait un fixture rejeté et un accepté dans
`tools/watchdogs/fixtures/`.
**Taille** : S pour `axle ports --check` ; M pour `pub(port)`.
**Sévérité** : 🟡.
**Dépendances** : aucune.

---

*Décisions de langage en attente : aucune n'est un défaut du compilateur, chacune
change ce qu'un programme a le droit d'écrire, et se tranche avec un
`compile_fail` qui fixe la réponse.*

### §0.07 — Narrowing casts — what the proof does not reach yet 🟡

`as` is refused when sema proves no value of the target's width is the
operand (`type_ops::report_provable_truncation`). One shape it cannot reach:

- **An unprovable narrowing is silent, and that is the deliberate half.**
  `(c - first) as i8` with `first` unbounded truncates: refusing it would
  reject every masked and bounded narrowing. The opt-in is
  `narrowChecked<T>(x)`, which traps instead. What is still missing is the
  *warning* — a way to be told which `as` in a file the compiler could not
  prove, without changing any of them. Sema has no warning channel
  (`SemanticError` is always an error; the `W0xxx` codes in
  `axle_diagnostics` have no producer), so that is the work: a severity on
  the diagnostic, a CLI flag to raise it, and a decision about which
  unprovable narrowings are worth naming. Shares its mechanism with §75.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/type_ops.rs` (`report_provable_truncation`),
`crates/0-base/axle_diagnostics` (aucun producteur `W0xxx`).
**Docs** : `.claude/docs/sema/` (page des conversions numériques).
**Repro** : `(c - first) as i8` avec `first` non borné : aucun diagnostic, troncature
silencieuse ; `narrowChecked<i8>(c - first)` est l'option qui trappe.
**Ce qui bloque** : aucun canal d'avertissement dans `SemanticError` (toujours une
erreur) ; il faut une sévérité sur le diagnostic, un drapeau CLI et la décision des
troncatures qui méritent un nom.
**Garde** : un test qui vérifie qu'un `as` non prouvé produit l'avertissement et
qu'aucune erreur n'est levée (le code ne change pas).
**Taille** : M.
**Sévérité** : 🟡.
**Dépendances** : §75 (même mécanisme).

### §83 — Un champ typé trait ne porte pas de propriété 🟡

`source : own InputStream` parse, mais le qualificatif est perdu au lowering : le
parser rabat `own` et `shared` sur le seul booléen `StructField.is_shared`
(`axle_parser/src/declarations/structs/class.rs`), et `type_def::lower_field`
ne lit ni l'un ni l'autre — il construit `HirField { name, ty, span,
visibility }`. Le cas dangereux est refusé plutôt que miscompilé : un champ
dont le trait a un implémenteur de classe réel est rejeté par
`hir_checks::trait_field_gate` (E0709), un champ sans implémenteur par E0605,
un champ à valeur boxée (§5.11.5) est autorisé — memory-safe, fuite
conservatrice — et `compile_pass/oop/primitive_to_trait_value_escaping.axle`
est le garde de ce dernier partitionnement.

**Reste à faire** — la tranche champ possédé / emprunté qui débloque
`BufferedInputStream` / `BufferedOutputStream` (§11.2) :
(1) AST/parser : porter une propriété à trois valeurs sur le champ (`own` /
emprunt simple / `shared`) ; (2) sema `lower_field` : envelopper le type du
champ par tier (`own`→`HeapOwned(User(trait))`, `shared`→`HeapShared(...)`,
simple→`Borrow(...)`), pour que la machinerie champ-pointeur / refcount / drop
existante le transcrive ; (3) brancher `calls::traits::trait_box::try_box_coercion` au
site de store de champ (`expr/assignment/mod.rs::assign`, entre le lowering du
rhs et `check_assignable`, miroir de `var_decl.rs`) ; (4) le single-free d'un
champ `own` demande la **représentation trait possédée** différée (libérer un
`HeapOwned(User(trait))` exige un destructeur dispatché par RTTI — le même trou
que §5.11.5 diffère), donc la tranche vue-empruntée (fuite acceptée,
memory-safe) passe d'abord et la tranche possédante suit.

**La face « emplacement de tableau » du même trou, observée sur un vrai programme**
(build Voxel `-O2`, 34,7 Mo — le chaînage est `Game.backend : dyn RenderBackend[]` →
`Renderer.backends : dyn GpuBackend[]` → `SoftBackend.meshes : Mesh[]`) : une valeur
fraîche stockée dans un emplacement de `dyn Trait[]` est **abandonnée**. La
classification d'un élément de trait passe par `peel_class_id`, obtient l'id du
*traject*, ne trouve aucun destructeur enregistré et retombe sur
`ArrayElementCleanup::None` : le tampon du tableau est libéré, ses éléments non.
Le symptôme est plus précis que « le dtor manque » et se lit dans l'IR lié : **le
`__dtor` de la classe est synthétisé puis jeté par DCE**, faute d'un seul site
d'appel — `grep Mesh___dtor` = 0 alors que `MeshBuilder_toMesh` et `Mesh_vertex`
sont présents et que la classe possède deux tableaux dynamiques. Deux voisins de la
même crate, sans `drop()` explicite, ont bien leur `__dtor` : la synthèse tourne, ce
c'est l'appel qui n'existe pas.

*Garde proposée* : un gate IR — « toute classe de `owns_heap` ayant au moins un site
de construction atteignable a une définition de dtor ou un site d'appel ». Un
échantillon `compile_pass` peut reproduire la forme (`let xs : dyn Boxed[] =
new dyn Boxed[1]; xs[0] = new Holder();`) mais **ne peut pas porter
`// ALLOC_BALANCED` avant que la fonctionnalité existe** : le manque est réel, et un
marqueur rouge casserait le balayage. Sa place est `tests/samples/pending_features/`,
ou l'échantillon compte-gouttes qui atterrit avec la fonctionnalité. En attendant,
`std/io` garde ses enveloppes texte fichier-seulement (`BufferedReader` /
`BufferedWriter` / `PrintWriter` sur un `FileInputStream` /
`FileOutputStream`, vol de handle).

**Où** : `crates/1-frontend/axle_parser/src/declarations/structs/class.rs`
(`is_shared`), `crates/2-sema/axle_sema/src/hir_builder/type_def/mod.rs`
(`lower_field`), `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs`
(`try_box_coercion`, non branché au store de champ), `crates/2-sema/axle_sema/src/hir_checks/`
(`trait_field_gate`, E0709).
**Docs** : `.claude/docs/sema/` (typage des traits), `.claude/docs/memory/` (propriété des champs).
**Repro** : `source : own InputStream` parse ; le qualificatif est perdu au lowering.
Champ dont le trait a un implémenteur de classe → E0709 ; sans implémenteur → E0605.
**Ce qui bloque** : la propriété à trois valeurs n'existe pas dans l'AST ni dans
`lower_field` ; la tranche possédée exige un destructeur dispatché par RTTI pour
`HeapOwned(User(trait))`, donc la tranche empruntée (fuite acceptée) passe d'abord.
Sur le tableau de `dyn Trait[]` : le `__dtor` synthétisé est jeté par DCE, faute
d'appel ; la garde proposée est le gate IR décrit ci-dessus.
**Garde** : `compile_pass/oop/primitive_to_trait_value_escaping.axle` (existant) ; le gate
IR proposé pour les classes `owns_heap` ; un `compile_pass` de `dyn Boxed[]` placé
dans `tests/samples/pending_features/`, sans marqueur `// ALLOC_BALANCED`.
**Taille** : L (AST, lowering, teardown RTTI).
**Sévérité** : 🟡 (fuite silencieuse sur tableau de trait ; refus propre ailleurs).
**Dépendances** : `§11.2` (BufferedInputStream), `§5.11.5` (valeur boxée).

### §84 — Modernisation des enums : ce qui bloque encore 🟡

Le cast `enum as <int>` et le motif façade (livré pour `LogLevel`) modernisent
proprement un module à fonctions natives, mais deux cas restent bloqués :

- **Méthode builder typée enum sur une classe handle native** (ex.
  `HttpRequest.setMethod(HttpMethod)`). Le discriminant côté synthèse est réglé :
  `stdlib_class::synthesize` choisit « tas régulier vs handle natif `i64` » sur la
  **surface d'instance native** de la classe
  (`declares_native_instance_method` — tout `extern "C" fn m(self, …)`), qui est
  l'ABI du receveur handle elle-même et reste stable quand on ajoute une façade.
  Ce qui bloque encore `HttpMethod` est une couche plus bas : le corps de la
  façade est compilé dans `stdlib.bc` par le build du stdlib, où la classe est
  déclarée localement et `self` est un pointeur de struct — tandis que l'appelant
  utilisateur passe le handle `i64`. Débloquer demande que le lowering côté
  déclaration (`hir_builder::type_def::class`) stampe le même verdict pour que le
  corps de façade compile avec le receveur handle. Cela touche toute classe
  portant un `extern "C" fn`, classes utilisateur comprises — un arbitrage
  @arch, pas un correctif local.
- **DayOfWeek** (datetime) différé — faible valeur face à la façade int→enum à
  sept branches plus le renommage des shims natifs.
- **Chemin de variante module-qualifié** (`fs::SeekOrigin::END`, où l'espace de
  noms est `fs::SeekOrigin` et non un `SeekOrigin` nu ou importé) : non résolu —
  `scoped_path` (`hir_builder/expr/leaves/scoped_path.rs`) le refuse avec un
  diagnostic qui nomme la forme. Contournement : `use …::SeekOrigin;` puis
  `SeekOrigin::END` nu.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/class.rs` (déclaration
locale de la classe, côté façade), `crates/2-sema/axle_sema/src/hir_builder/expr/leaves/scoped_path.rs`
(refus du chemin module-qualifié), `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs`
(choix tas / handle `i64`, via `handle_verdict.rs`).
**Docs** : `.claude/docs/stdlib/` (façades et classes handle), `.claude/docs/sema/` (lowering des classes).
**Repro** : `fs::SeekOrigin::END` → diagnostic de `scoped_path` ; `use fs::SeekOrigin;`
puis `SeekOrigin::END` compile. `HttpRequest.setMethod(HttpMethod)` reste bloqué.
**Ce qui bloque** : le corps de façade est compilé dans `stdlib.bc` où `self` est un
pointeur de struct, alors que l'appelant passe le handle `i64` ; le verdict doit être
stampé côté déclaration (arbitrage `@arch`, touche toute classe portant un `extern "C" fn`).
`DayOfWeek` est différé pour faible valeur.
**Garde** : un `compile_pass` pour la forme `use … ; Enum::VARIANT` ; un `compile_fail`
sur `fs::SeekOrigin::END` tant que le chemin module-qualifié n'est pas résolu.
**Taille** : M (chemin qualifié) ; L (méthode builder sur handle natif).
**Sévérité** : 🟡.
**Dépendances** : aucune.

### 253. Aucun paramètre par défaut 🟡

`Parameter` porte `{ name, param_type, ownership, span, noalias }` — **aucun champ
de valeur par défaut**, et le parser n'a aucune branche pour en lire un
(`crates/0-base/axle_ast/src/declaration/function.rs:176`). La stdlib entière
compense par des **familles de noms** — `appendI32` / `appendI64` / `appendF64` /
`appendBool`, `substring` / `substringFrom`, `nextLine` / `nextI32` / `nextI64` —
et le consommateur par le motif *options record*, qui est bon mais **imposé** :
sans défaut de paramètre, une classe qui veut un second chemin de construction
passe par une `static fn` — la surcharge de **constructeur**, elle, est livrée.

**Ce qui le bloque** : rien de structurel. Le champ est à ajouter à `Parameter`,
la règle de remplissage est celle qui existe déjà pour les défauts de `struct`
(**expression constante**, E0760), et les arguments nommés (E0745) fournissent
déjà la liaison argument → paramètre. Le point à trancher est l'**ordre
d'évaluation** quand un défaut suit un argument nommé.

**Garde** : un `compile_pass` sur `fn f(x : i32, scale : f64 = 1.0)` appelé des
trois façons (positionnel complet, tronqué, nommé), et un `compile_fail` sur un
défaut non constant, aligné sur E0760.

**Où** : `crates/0-base/axle_ast/src/declaration/function.rs` (`Parameter`, sans
champ de défaut), `crates/1-frontend/axle_parser/src/` (la lecture des paramètres),
`crates/2-sema/axle_sema/src/error/msg/oop.rs` (`struct_field_default_not_constant`,
E0760, à réutiliser), arguments nommés E0745 dans `crates/2-sema/axle_sema/src/error/msg/access.rs`.
**Docs** : `.claude/docs/language/` (fonctions et paramètres) ; `.claude/docs/errors/codes/` (E0745, E0760).
**Repro** : `fn f(x : i32, scale : f64 = 1.0)` — le paramètre n'a pas de valeur
par défaut dans l'AST (constat vérifié : `Parameter` n'a que `name`, `param_type`,
`ownership`, `span`, `noalias`).
**Ce qui bloque** : rien de structurel ; le point à trancher est l'ordre
d'évaluation d'un défaut qui suit un argument nommé.
**Taille** : M.
**Sévérité** : moyenne (la stdlib paie en noms dupliqués).
**Dépendances** : §302 (ergonomie de surface), §15.5.

### 112. Un motif de `match` ne couvre ni un tuple ni un littéral flottant 🟢

> **Décidé (revue API 2026-11)** : le motif de **tuple** est requis
> (`match (x, y) { (0, 0) => …, (_, 0) => …, … }`). La règle de couverture d'un
> produit reste le bloqueur ; le flottant reste hors périmètre.

`axle_ast::pattern::Pattern` porte sept formes — `Variant`, `Literal`,
`Binding`, `Wildcard`, `Or`, `Range`, `Struct` — et ni un produit à N
champs ni un flottant n'en fait partie. Un motif de tuple tombe donc dans
l'arm `_` de `pattern_lower.rs`, un flottant sur l'arm `AstKind::FloatLiteral`
juste au-dessus, et les deux ressortent en `HirPattern::Unsupported` : le
message est celui de `NON_LITERAL_EXPR` dans le premier cas, ce qui nomme
la mauvaise cause.

Ce n'est pas le parsing qui bloque, c'est la sémantique, et les deux moitiés
ont chacune un obstacle nommé :

- **Flottant** — l'interprétation. `-0.0 == 0.0` est vrai et `NaN == NaN`
  est faux, donc `match x { 0.0 => … }` ne veut rien dire tant que la
  question « quelle égalité » n'est pas tranchée. Le stdlib la tranche
  déjà de deux façons incompatibles : `sortKey` et `compare` ne rangent
  pas `-0.0` et `+0.0` du même côté. Un motif flottant forcerait à choisir
  une réponse pour la surface, là où le catalogue d'optimisations a
  explicitement refusé de le faire pour le tri.
- **Tuple** — l'exhaustivité. `TupleShape` existe et porte l'arité et les
  labels (`stmt/destructure.rs`), donc la descente par élément est à
  portée ; ce qui manque est la règle de couverture d'un produit à labels,
  et elle n'est pas locale : `HirPattern::EnumVariant` ne compte pour la
  couverture que par variante, et `missing_enum_variants` n'a pas de
  pendant « produit ». Poser le motif sans la règle donnerait un `match`
  exhaustif d'apparence qui retombe sur `axle_panic_msg`.
- **Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs` (`convert_pattern` : la branche `_ => HirPattern::Unsupported(pat_msg::NON_LITERAL_EXPR)` absorbe le tuple et le flottant), `crates/1-frontend/axle_parser` (pas de forme produit dans `Pattern`).
- **Docs** : `.claude/docs/sema/` (match), `.claude/docs/language/` (motifs).
- **Ce qui bloque** : l'interprétation de `0.0` (`-0.0 == 0.0`, `NaN`) n'est pas tranchée ; la règle de couverture d'un produit à labels n'existe pas.
- **Garde** : un `compile_fail` (diagnostic propre, pas `NON_LITERAL_EXPR`) pour un motif de tuple et pour un flottant.
- **Taille** : M (tuple) ; S (diagnostic seul).
- **Dépendances** : décision de sémantique flottante (design).

Le motif de chaîne, lui, **est** supporté — `HirPattern::StringLiteral`,
avec la nullabilité du scrutinee stampée par sema pour que codegen sache
s'il garde le `null` avant `__stringEquals` ; il n'est mentionné ici que
parce que la page codegen le rangeait avec les deux autres.

### 5.11 Trait / generics surface — residual edges 🟢

The type-system refonte wired the trait / generics surfaces (landed work in
`git log`). The residual edges below remain (not blockers); they are kept as
**stable, non-sequential ids** so doc / sample cross-references stay valid.

**Still deferred.** Owned-trait representation (single-free of an escaping boxed
primitive, `String` boxing, `own`/`shared` trait-typed fields parse-only —
§5.11.5) and blanket impl membership in the primitive-conformance table
(§5.11.6).

5. **Primitive→trait coercion — escaping single-free residual.** Box-on-coercion
   is wired at every primitive→trait slot. Residual: an escaping heap box
   reached through a *trait-typed binding* is **conservatively leaked**
   (memory-safe), because a trait-typed binding is a borrow-view neither
   `drop_insertion` nor `synth_dtor` claims. True single-free under escape needs
   an **owned-trait representation** (`own D` / boxed-trait); `String` is
   excluded from box-on-coercion — `classify` admits only a trivially-copyable
   scalar (`is_value_primitive`) or a copy-safe `struct` / `enum` value, and
   `HirType::String` is neither — because an escaping boxed `String` would
   use-after-free its buffer.
   - **Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (classification des bindings, qui ne réclame pas une référence de trait), `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/`, `crates/0-base/axle_hir/src/ty/` (`HirType`).
   - **Docs** : `.claude/docs/sema/typing/traits-and-generics.md`, `.claude/docs/memory/runtime/destructors.md`.
   - **Ce qui bloque** : il faut une représentation de trait possédée (`own D` / trait encapsulé) ; `String` reste exclu du box-on-coercion tant que sa libération n'est pas garantie. Décision de conception avant le code.
   - **Garde** : un test de libération unique d'une boîte échappée via un binding typé trait.
   - **Taille** : L.
   - **Dépendances** : §83 (champ typé trait), §5.11.6 (conformité des primitifs).

6. **Blanket impls have no spelling.**
   An impl block names one concrete target type (a primitive, `string`, a
   `struct` or an `enum`); there is no `_` / `_ where …` form, so a type is
   equipped only by being named. A structural-conformance path for primitives,
   beside the one `satisfies` already runs for classes, would let a blanket
   form cover an unbounded set later. Ergonomics, no soundness.
   - **Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_def.rs` (`TraitImplLowering`), `instantiate/bounds.rs` (`satisfies`, sous `crates/2-sema/axle_sema/src/hir_builder/`).
   - **Docs** : `.claude/docs/sema/typing/traits-and-generics.md`, `docs/src/recipes/oop.md` (« impl blocks »).
   - **Ce qui bloque** : la table d'appartenance exacte ne représente pas un ensemble couvert non borné ; il faut un chemin de conformité structurelle pour les primitifs.
   - **Garde** : un `compile_pass` d'une borne `<T: Trait>` satisfaite sans nommer le type.
   - **Taille** : M.
   - **Dépendances** : aucune.

7. **An impl-block arm cannot read the fields of a struct declared below its trait.**
   Pass 3 lowers declarations in source order and `TraitImplLowering` lowers a
   block's arms where the trait stands, so a struct or enum target declared
   further down is still a reservation whose fields are empty. Repro: a
   `trait Area { fn area(self) : i32; impl Rect : Area { area => self.w } }`
   followed by `struct Rect { w : i32; }` reports **E0016** (`Field w not found
   on type Rect`) at the arm. The same order also hides the block's methods from
   any function declared above the trait. Kind checks and the content checks of
   `hir_checks::impl_target_shape` do not depend on the order.
   - **Où** : `crates/2-sema/axle_sema/src/hir_builder/passes/lower_decls.rs` (`on_trait`), `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_impl.rs`.
   - **Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md`.
   - **Ce qui bloque** : les définitions de types et les corps se lisent dans la même passe ; il faut séparer la pose des définitions du lowering des corps pour que les blocs voient toutes les cibles.
   - **Garde** : un `compile_pass` où la cible est déclarée sous le trait et un bras lit un champ.
   - **Taille** : M.
   - **Dépendances** : aucune.

8. **An impl block does not reach a supertrait contract, a nullable receiver, or a struct's `:` clause.**
   - A **supertrait**: `answers_contract` reads the trait's own `methods`, and the box inventory mints only the block's trait, so `trait B : A` + `impl X : B` cannot answer or dispatch an `A` method.
   - A **nullable** struct/enum receiver (`Rect | null`, `?.`): `try_impl_method` peels only the owning wrappers, so the call reports E0015.
   - A **struct type argument with a `:` clause** (no block) in a generic bound: `bound_dispatch` finds no impl row and no class body, so the `TraitMethod` survives with a value receiver and codegen refuses with `TRAIT_DISPATCH_RECEIVER_NOT_PTR`. The shape predates blocks.
   - **Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_impl.rs` (`answers_contract`), `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs`, `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_fallback.rs`, `crates/2-sema/axle_sema/src/hir_passes/dispatch/bound_dispatch.rs`.
   - **Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md`.
   - **Ce qui bloque** : a contract closure for blocks, nullable payload unwrapping, and a static body for a struct's clause method.
   - **Garde** : a `compile_pass` per shape once fixed.
   - **Taille** : L.
   - **Dépendances** : aucune.

9. **A trait default whose trait was not known at reservation.**
   A graft row now carries the trait id the reservation could name — a local
   trait declared above the implementer, or a dependency trait — so a call
   lowered **above** the class reads the contract (return type, arity,
   coercions) instead of the placeholder function, which has no body yet. Two
   shapes still fall back to the reserved function's signature:
   - a local trait declared **below** the implementer (pass 1 has no id for it
     when the graft is reserved);
   - a stdlib trait whose name lookup misses (the trait is synthesized under a
     name the reservation does not see).
   A generic trait's contract is deliberately not used: the graft's specialised
   body is the authority.
   - **Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default.rs` (`defaulted_grafts`), `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default_metadata.rs`, `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default_value.rs`, `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_fallback.rs`.
   - **Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md`.
   - **Ce qui bloque** : a trait declared below its implementer has no id at pass 1; a name lookup for a stdlib trait is not the id table's answer.
   - **Garde** : `tests/samples/compile_pass/trait_default_call_above_class.axle` for the fixed shape.
   - **Taille** : S.
   - **Dépendances** : aucune.

Note: `dyn Trait` is a clarity marker over the RTTI path today (no real
fat pointer); that is a deliberate impl note, not a bug — see
`sema/typing/traits-and-generics.md`.

### 5.12 Overload resolution — no ambiguity detection 🟢

Source (folded): sprint-11 expr-call-dispatch audit (S3).

`resolve_overload` (`hir_builder/expr/dispatch/calls/args/resolution.rs`) now
scores candidates (exact `<` numeric-widened) and picks the tightest, but
when two overloads tie on score the **first by declaration order wins
silently** — no ambiguity diagnostic. A genuinely ambiguous call (two
equally-specific overloads both accepting the args) should be an error,
not an order-dependent pick. Deferred: low priority (no shipped code hits
it; the corpus has no type-based overload set), but a real diagnostic gap.
Fix when overloading gets first-class corpus coverage: emit an "ambiguous
call" error when ≥2 candidates share the minimum score.

- **Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/args/resolution.rs` (`resolve_overload`, lignes 58-102).
- **Docs** : `.claude/docs/sema/lowering/type-resolution.md` (« Overload scoring »).
- **Ce qui bloque** : rien de mécanique ; la règle « premier par ordre de déclaration » n'a pas de diagnostic et aucun corpus n'expose d'égalité. Le code d'erreur reste à minter (E-code libre à vérifier).
- **Garde** : un `compile_fail` avec deux surcharges de score égal ; un test unitaire de `resolve_overload` sur égalité.
- **Taille** : S.
- **Dépendances** : aucune.
- > **À reconfirmer :** la doc « Overload scoring » décrit un choix « le plus serré » ; le comportement à égalité n'a pas été relu ligne à ligne.

---

### §73. Aucune assertion à la compilation 🟢

Zéro occurrence de `static_assert` dans `crates/`, `.claude/docs/` et `docs/`.
Un programme qui veut vérifier une taille ou un décalage le fait à l'exécution.

**Ce qui le bloque** : rien de structurel, et c'est ce qui rend l'entrée
intéressante. Le substrat existe déjà — `SizeOf` et `OffsetOf` sont des nœuds
AST (`crates/0-base/axle_ast/src/expression/mod.rs`) et `hir_builder/int_eval`
évalue déjà des entiers sous une politique de débordement. Ce qui reste à
choisir est le **périmètre const-évaluable** : la même question que `§31` pose
sur `int_eval`, et les deux se répondent ensemble ou l'une contredira l'autre.

**Où** : `crates/0-base/axle_ast/src/expression/mod.rs` (`SizeOf`, `OffsetOf`),
`crates/2-sema/axle_sema/src/hir_builder/int_eval` (évaluation d'entiers).
**Docs** : `.claude/docs/sema/` (pas de page dédiée aux assertions de compilation).
**Repro** : aucune forme `static_assert` n'existe ; un programme qui veut
`sizeof(T) == 8` ne le sait qu'à l'exécution.
**Ce qui bloque** : le périmètre const-évaluable (décision partagée avec §31).
**Garde** : un `compile_pass` qui passe une assertion vraie et un `compile_fail`
sur une assertion fausse, une fois la forme choisie.
**Taille** : M.
**Sévérité** : 🟢.
**Dépendances** : §31 (périmètre de `int_eval`).

### §29 — `&param` ne compte pas comme une mutation pour E0281 🟢

`hir_checks/ownership/mutate.rs:45` lit `lvalue_write_target`, qui rend une
*destination* et jamais un `ExprWrite::AddrOf` — livrer une adresse nomme un
opérande, pas une destination. Donc `&p` sur un paramètre `borrowed` ne déclenche
pas E0281, alors qu'un store à travers ce pointeur mute exactement ce que le
diagnostic protège.

Ce n'est pas un trou de solidité : la couche mémoire ne s'appuie pas dessus, et
tout ce qui en dépend (LICM, CSE, l'élision de bornes, la preuve de terminaison,
la propriété des `String` FFI, les idiomes tableau) lit `axle_hir_facts::place::addr_taken`.
C'est une question de **complétude de diagnostic**, et donc de langage : élargir
E0281 rejette des programmes acceptés aujourd'hui. À trancher volontairement, avec
un `compile_fail` qui fixe la réponse — pas en effet de bord d'un refactor.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/mutate.rs` (ligne 45,
`lvalue_write_target`), `crates/2-sema/axle_hir_facts/src/place` (`addr_taken`).
**Docs** : `.claude/docs/sema/checks/` (page E0281 / ownership).
**Repro** : `fn f(borrowed p : T) { let q = &p; … }` — `&p` ne déclenche pas E0281.
**Ce qui bloque** : une décision de langage sur la complétude du diagnostic
(élargir E0281 rejette des programmes acceptés aujourd'hui).
**Garde** : un `compile_fail` qui fixe la réponse retenue.
**Taille** : S.
**Sévérité** : 🟢.
**Dépendances** : aucune.

### §21.8 — `T | null` sur un type valeur **possédant une ressource** 🟢

La représentation taguée `{ i1 present, T value }` couvre maintenant les
types valeur, mais seulement ceux qui ne possèdent rien
(`HirProgram::is_inert_value_type`). Un `struct` portant une `string`, un
objet, un handle `Shared`/`Weak` ou un tableau est refusé par
`hir_checks::nullable_repr` avec un message qui nomme la raison.

Ce qui bloque : la libération devrait être **conditionnée au drapeau
`present`**, et `drop_insertion` n'a pas de forme pour un teardown
conditionnel — il émet la libération d'un local possédant, pas « libère si
le flag est vrai ». Tant que cette forme n'existe pas, accepter le type
échangerait un diagnostic clair contre une fuite silencieuse.

Le jour où elle existe : le refus est une seule fonction
(`hir_checks/nullable_repr.rs`), et la représentation est déjà là.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/types/nullable_repr.rs` (refus),
`crates/0-base/axle_hir/src/program/model/value_type.rs` (`is_inert_value_type`).
**Docs** : `.claude/docs/memory/` (teardown conditionnel, `drop_insertion`).
**Repro** : `T | null` où `T` est un `struct` portant une `string` → refus de
`nullable_repr` avec le message qui nomme la raison.
**Ce qui bloque** : une forme de teardown conditionnel dans `drop_insertion`
(libérer si `present` est vrai).
**Garde** : un `compile_fail` sur le refus d'un `T | null` possédant une ressource
doit rester rouge jusqu'à la forme ; > **À reconfirmer :** les `compile_fail`
présents sous `tests/samples/compile_fail/types/nullable_*` couvrent les scalaires,
pas ce cas. Un `compile_pass` une fois la forme écrite.
**Taille** : L (teardown conditionnel).
**Sévérité** : 🟢.
**Dépendances** : aucune.

### §4.1 — Des handles dans une classe utilisateur : tag ou génération d'abord 🟢

Un handle de classe stdlib est l'adresse brute d'un `Box` Rust, élargie en
`i64`, sans marque en bande. Pour le stdlib, ce modèle est sain par
construction :

- **Pas de mauvais `T`** : codegen émet le symbole FFI typé par le type
  *statique* du receveur, donc un handle `HashMap` n'atteint jamais une méthode
  d'une autre classe.
- **Pas de double `close` fatal** : `close()` libère la ressource et jamais
  l'enregistrement — il est idempotent, et la libération de la ressource est un
  devoir de l'auteur tenu par E0511 (`hir_checks/closeable_check.rs`).
- **Un seul destructeur du `Box`** : chaque appel de production à
  `handles::release` est un shim `__release`, que `drop_insertion` insère à la
  sortie de portée de l'unique propriétaire. Un handle passé à `spawn`, stocké ou
  rendu est retiré de ce propriétaire.

**Ce qui le bloque** : rien aujourd'hui — aucune surface n'expose un handle à une
classe utilisateur. Le jour où il y en a une, les deux premières garanties ne
tiennent plus (le symbole n'est plus émis par le compilateur), et il faut choisir
avant : un `struct Handle { tag: u16, generation: u16, ptr }` packé dans 64 bits
(un masque par accès, et la détection d'un use-after-free), ou un ensemble
process des handles vivants consulté dans `with` / `with_mut`.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs` (E0511,
devoir de libération), `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/cleanup.rs`
(shim `__release` inséré par `drop_insertion`).
**Docs** : `.claude/docs/memory/` (destructeurs, `runtime/destructors.md`) ; `.claude/docs/stdlib/`.
**Repro** : aucune surface n'expose un handle à une classe utilisateur aujourd'hui.
**Ce qui bloque** : rien ; le choix (tag/génération packé ou ensemble process des
handles vivants) est à faire avant la première surface utilisateur.
**Garde** : un test use-after-free sur un handle utilisateur, à écrire avec la surface.
**Taille** : M (le choix), puis M pour l'implémentation retenue.
**Sévérité** : 🟢.
**Dépendances** : aucune.

### 251. Aucun label de boucle 🟢

`StatementKind::Break` / `Continue` ne portent pas de label
(`crates/0-base/axle_ast/src/statement.rs:104`), et la doc l'énonce sans le
déplorer (« nested loops are swallowed by the inner-most »). Sortir d'une double
boucle s'écrit donc avec un booléen sentinelle relu en tête de boucle externe, ou
en extrayant une fonction — deux formes que le corpus réel emploie.

**Ce qui le bloque** : rien. Un champ dans les deux nœuds AST, un dans le HIR
(ciblage du `BreakStmt` / `ContinueStmt`), un label LLVM par boucle étiquetée.
C'est le plus petit chantier de langage identifié dans ce ledger.

**Garde** : un `compile_pass` à deux boucles imbriquées sortant par
`break outer;`, plus un `compile_fail` sur un label qui ne nomme aucune boucle
enclavante.

**Où** : `crates/0-base/axle_ast/src/statement.rs` (`StatementKind::Break` /
`Continue`, variantes sans champ), `crates/2-sema/axle_sema/src/hir_checks/flow/break_continue.rs`
(résolution par `loop_depth`, E0008 / E0013).
**Docs** : `.claude/docs/sema/checks/` (la page de `break_continue`) ;
`.claude/docs/language/` pour la surface des boucles.
**Repro** : écrire `for (i of 0..3) { for (j of 0..3) { break outer; } }` — non accepté (aucun
champ label dans l'AST). Constat vérifié : `Break` et `Continue` restent des
variantes sans champ.
**Ce qui bloque** : rien de structurel (champ AST, champ HIR, label LLVM par
boucle étiquetée). Décision de surface seulement : la syntaxe du label.
**Taille** : M.
**Sévérité** : faible (contournement par booléen sentinelle).
**Dépendances** : §230 (forme de la boucle `for`).

### 252. Un mot réservé est réservé partout, et le diagnostic ne le dit pas 🟢

`KEYWORDS` (`crates/1-frontend/axle_lexer/src/keywords.rs`) est une liste **plate**,
et elle contient `type`, `of`, `drop`, `super`. `of` n'a de sens que dans
`for (x of xs)`, et `drop` que devant un opérande (`drop x;`) ou comme nom du
destructeur.

Le refus se paie deux fois — un nom impossible (`BitmapFont::of(face)`, tout champ
nommé `type`) et un message qui **pointe le nom
sans dire qu'il est pris**, ce qui envoie l'auteur chercher une faute de frappe là
où il y a une collision.

**Pour le fermer** : un diagnostic qui nomme le mot réservé ; un `of` **contextuel**
(seul le parseur d'en-tête de `for` le reconnaît) ; `drop` contextuel, comme
`share` et `unshare`.

**Garde** : un `compile_fail` par mot, dont le message le nomme, et un
`compile_pass` qui déclare une méthode `of` sur une classe utilisateur.

**Où** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`, liste plate :
`type`, `super`, `drop`, `of`), `crates/1-frontend/axle_parser/src/parser/cursor.rs`
(`expect_identifier`, qui accepte déjà `shared` / `ptr` / `new` / `self` comme
noms), `crates/1-frontend/axle_parser/src/messages.rs`.
**Docs** : `.claude/docs/language/` (surface des mots réservés) ; `tests/programs/smalt/LIMITATIONS.md` §2.3 (cas vécu).
**Repro** : `BitmapFont::of(face)` ou `let of = 1;` — le parseur rejette
le nom.
**Ce qui bloque** : décision de surface (quels mots restent réservés ; `of`
et `drop` contextuels). Le
message de diagnostic : `> **À reconfirmer :**` le texte exact de
`messages::expected_identifier` n'a pas été relu pour cette entrée.
**Taille** : M.
**Sévérité** : faible (contournable par renommage).
**Dépendances** : §300 (`Thread` au prélude), §302 (ergonomie de surface).

### 3.5 Lambdas — the captures that are still refused

Les trois formes qui n'ont pas d'environnement sont livrées. Une lambda
non capturante est hissée en `HirFunction` et devient une `FnValue(fid)` ; une
lambda qui capture un scalaire par valeur — ou un `Shared<T>` co-détenu — hisse
son corps et devient un `HirClosure` portant `captures: Vec<Capture>` (source,
mode, `refcount_on_capture`), chaque lecture de capture étant réécrite en
`HirExprKind::EnvCapture` et lue dans la frame créatrice. C'est
`hir_passes::escape` (walker `EscapeCollector`) qui choisit le tier de
l'environnement — pile en alloca, ou tas libéré par `DropClosureEnv` — et
`ClosureEnvLayout` en donne les types de champs à codegen. Ce qui reste refusé
avec un diagnostic pointé : capturer `self` ou imbriquer une closure capturante
(E0700) ; capturer une valeur possédante non scalaire (E0731) ; écrire dans une
capture (E0733) ; faire franchir `spawn` / `await` à une closure capturante
(E0734). La syntaxe `async` des lambdas n'existe pas : le parser pose
`is_async: false` sur toute lambda (`axle_parser::expressions::lambda`), c'est
PROP-068 (§15.5). Les surfaces ci-dessous attendent la fin de cette liste :

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `ArrayList<T>.sort(cmp : (T, T) => i32)` — sort with a **custom comparison
  passed inline as a non-capturing lambda** (TS-style `(a, b) => i32`), instead
  of the default `sort()` order, driving the `compare`-shaped introsort with the
  user comparator. `ArrayList` ships `sort()` / `sortDescending()` /
  `sort(dir : Sort)` and no function-typed overload. The method-overload
  machinery it needs works on a generic stdlib class, and non-capturing lambdas
  compile. Remaining work: thread the comparator through a dedicated comparator
  introsort (the current introsort calls the `compare` builtin directly). A
  comparator that captures `self` or nests a capturing closure still waits on
  the E0700 enabler.

- **Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/escape/` (`EscapeCollector`), `crates/5-stdlib/axle_stdlib/axle/` (surfaces absentes : `Optional.map`, `Stream`, `Map.computeIfAbsent` ne sont pas trouvés), `crates/5-stdlib/axle_stdlib/axle/collections/` pour `ArrayList.sort(cmp)` (la recherche ne trouve que `sort` / `sortDescending` sans surcharge fonctionnelle).
- **Docs** : `.claude/docs/stdlib/collections.md` (« Sort algorithm selection »), `.claude/docs/sema/` (escape).
- **Ce qui bloque** : (1) les surfaces Optional / Stream / computeIfAbsent attendent le modèle de capture (§3.5 lui-même : les captures `self` et closures imbriquées restent E0700) ; (2) `ArrayList.sort(cmp)` attend une surcharge fonctionnelle et un introsort qui appelle le comparateur utilisateur au lieu du `compare` intégré.
- **Garde** : un `compile_pass` d'un `sort` à lambda non capturante ; un `compile_fail` E0700 pour un comparateur capturant `self`.
- **Taille** : M par surface.
- **Dépendances** : E0700 (§3.5 lui-même) ; §15.1 n'est pas requis.
- > **À reconfirmer :** `crates/5-stdlib/axle_stdlib/README.md` (« Known limitations ») confirme l'absence des surfaces lambda ; l'état exact de la surcharge `sort(cmp)` n'a pas été rejoué.

### 5.6 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker covers `Bool`, plain enums and enums with data: a
match on an enum scrutinee names each uncovered variant
(`match_not_exhaustive_enum`), a `Nullable<Enum>` scrutinee counts `null` as an
extra obligation (`match_expr::missing_enum_variants`), and payload-binding
`HirPattern::EnumVariant` arms count for coverage. Residual: **sealed class
hierarchies** for exhaustive catch arms — `match_expr` declines class
exhaustiveness outright, and there is no `sealed` keyword; it needs RTTI
dispatch plus a sealed-set closure analysis.
- **Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/` (`missing_enum_variants`).
- **Docs** : `.claude/docs/language/` (enums, match), `.claude/docs/sema/`.
- **Ce qui bloque** : pas de mot-clé `sealed` ; l'analyse d'ensemble scellé n'existe pas.
- **Garde** : un `compile_fail` sur `match` d'une hiérarchie de classes sans `default`.
- **Taille** : L.
- **Dépendances** : dispatch RTTI (`axle_common::abi::rtti`) et la syntaxe `sealed` (design à décider).

### 5.7 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design — the catch-all
`_ => from.is_numeric() && to.is_numeric()` arm in
`assignability/rules.rs`, which sits below the cross-signedness and
float→int refusals but above no narrowing rule of its own.
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the extern "C" fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

- **Où** : `crates/2-sema/axle_sema/src/assignability/mod.rs` (`AssignContext`, règles de `rules.rs`), `crates/5-stdlib/axle_stdlib/axle/ffi/libc/` (signatures FFI).
- **Docs** : `.claude/docs/sema/typing/` (assignabilité).
- **Ce qui bloque** : décision de conception (tolérer ou resserrer) ; resserrer casse les signatures FFI qui passent `i64` pour `i32`.
- **Garde** : un `compile_fail` `i64 → i32` en `Return` une fois la décision prise ; le test `int_to_float_accepted_in_loose_contexts` tient la voie inverse.
- **Taille** : M (migration stdlib) ou S (acceptation documentée).
- **Dépendances** : décision de conception seule.

### 15.5 Syntax coherence sweep — résidu

Source : [`../audit/proposals/language/syntax-propositions-ouvertes.md`](../audit/proposals/language/syntax-propositions-ouvertes.md)
— les propositions encore ouvertes, côté syntaxe comme côté sema.
PROP-068 (async lambda parsing) stays gated on closures.
Le nullable a été **tranché dans l'autre sens** que PROP-002 : il reste
`T | null`, cf.
[`../audit/decisions/axle-syntax-coherence-audit.md`](../audit/decisions/axle-syntax-coherence-audit.md)
§2.

Ce qui reste ouvert du catalogue de cohérence de syntaxe tient en trois
entrées, chacune reproduite :

- PROP-049 : `?[idx]`, l'accès indexé nullable. `SafeMethodCall` et `SafeFieldAccess`
  existent (`axle_ast::expression`, construits dans
  `axle_parser::expressions::postfix`) ; `SafeIndexAccess` n'existe pas —
  `Token::SafeNav` ne branche que sur `(` ou un identifiant.
- PROP-047 : un sous-motif littéral dans un variant. `Some(x)` lie, `Some(0)`
  est une erreur de parse.
- PROP-029 : `parse_field_separator` accepte toujours indifféremment `,`, `;`
  ou rien entre deux champs — le corpus a été normalisé, pas la grammaire.

Each proposition is independent.

- **PROP-049 (`?.` sur un index)** — **Où** : `crates/1-frontend/axle_parser/src/expressions/postfix.rs` (construction de `SafeMethodCall` / `SafeFieldAccess`), `crates/1-frontend/axle_ast/src/expression/` (pas de `SafeIndexAccess` trouvé). `Token::SafeNav` existe (`axle_lexer/tests/operators.rs`). **Docs** : `.claude/docs/language/` (opérateurs, `?.`). **Ce qui bloque** : décision de forme (`a?[i]`) puis un nœud AST / HIR. **Garde** : un `compile_pass` `arr?[0]` et un `compile_fail` hors nullable. **Taille** : M. **Dépendances** : `T | null` (§21.8 pour la nullabilité de valeur).
- **PROP-047 (sous-motif littéral dans un variant)** — **Où** : `crates/1-frontend/axle_parser/` (motif `Some(…)`), `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`. **Docs** : `.claude/docs/language/` (match). **Ce qui bloque** : le motif de variant n'accepte qu'un lieur ; `Some(0)` est une erreur de parse. **Garde** : `compile_pass` `match o { Some(0) => … }`. **Taille** : M. **Dépendances** : §112 (couverture des motifs).
- **PROP-029 (séparateur de champs)** — **Où** : `crates/1-frontend/axle_parser/` (`parse_field_separator`). **Ce qui bloque** : la grammaire accepte `,`, `;` ou rien ; le corpus est normalisé, pas la grammaire. **Garde** : `compile_fail` pour un séparateur refusé (à choisir). **Taille** : S. **Dépendances** : `axle_fmt` (sortie canonique).

### §27 — La confidentialité des champs s'arrête au seuil du stdlib

`is_visible_here`
([`hir_builder/visibility/mod.rs`](../../crates/2-sema/axle_sema/src/hir_builder/visibility/mod.rs))
rend `true` pour tous les barreaux quand `ctx.is_stdlib_module`. Le
drapeau n'est posé que si la **source compilée** est un module du stdlib,
donc il n'accorde rien au code utilisateur — mais à l'intérieur du
stdlib, un champ ne protège personne : aucun des 54 fichiers `.axle` ne
marque un champ d'un barreau restrictif (quatre fichiers `net/` en
marquent quelques-uns `pub`) et un module en lit librement un autre.

Ce n'est pas un trou de sûreté, c'est une dette d'hygiène : le jour où le
stdlib est annoté, le court-circuit se retire et la règle vaut partout.
La marche à suivre pour vérifier que l'annotation est complète est de
retirer l'estampille et de constater que le stdlib compile encore — un
échantillon qui passe **avec** le court-circuit ne prouve rien.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/visibility/mod.rs`
(`is_visible_here`, court-circuit `ctx.opts.is_stdlib_module` ligne 81).
**Docs** : `.claude/docs/sema/` (page de visibilité, `visibility`).
**Repro** : retirer l'estampille `is_stdlib_module` puis compiler le stdlib : c'est
la seule vérification de complétude (aucune mesure faite ici).
**Ce qui bloque** : l'annotation des barreaux du stdlib (`axle_stdlib/axle/`),
qui n'est pas faite ; le court-circuit reste nécessaire tant qu'elle manque.
**Garde** : un `compile_fail` qui lit un champ privé d'un module stdlib une fois le
court-circuit retiré.
**Taille** : M (annotation du stdlib, puis retrait du court-circuit).
**Sévérité** : 🟢 (dette d'hygiène : le code utilisateur n'en bénéficie pas).
**Dépendances** : `§11.2` (modules du stdlib à terminer).

### §28 — Un littéral de struct initialise un champ que le site ne voit pas

`S { champ: … }` n'est pas passé par `lookup_field` : le littéral
construit la valeur entière et pose chaque champ par son nom, sans
consulter le barreau. L'**écriture** à travers une valeur existante est
refusée, la **construction** ne l'est pas.

Refuser la construction mettrait la migration sur le geste le plus
courant du corpus, pour un gain faible : le littéral pose une valeur
neuve, il ne franchit pas une encapsulation déjà établie. À décider
volontairement, pas par omission — d'où cette entrée.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs`
(`lookup_field`, appelé pour la lecture et l'écriture par champ, pas pour le
littéral de construction).
**Docs** : `.claude/docs/sema/` (visibilité des membres).
**Repro** : `S { champ: 1 }` depuis un module qui ne voit pas `champ` compile ;
`s.champ = 2` sur une valeur existante est refusé.
**Ce qui bloque** : une décision de langage (accepter la construction comme
« valeur neuve » ou la refuser), pas du code manquant.
**Garde** : un `compile_fail` sur `S { champ: … }` une fois la décision prise.
**Taille** : S.
**Sévérité** : 🟢.
**Dépendances** : aucune.

### 230. La boucle `for … of` n'exprime pas ce que `while` couvre encore

Toutes les formes de `for` observées dans le corpus se réduisent à
`for (v of 0..n)` / `for (v of 0..x.y)`. Manquent : un pas
(`for (i of 0..n step 2)`), la descente (`for (i of n..0)` ou `.rev()`) et
l'index d'un tableau (`for ([i, v] of arr)`). Tant que ces cas ne sont pas
couverts, le code contourne par l'incrément manuel (`x = x + 1`, dont les
`i = i + 1` en fin de `while`) et par le `while` à deux compteurs.

Rien ne bloque techniquement : c'est une **décision de surface** (la grammaire
du `for`) avant d'être un chantier. Le `for` classique (`for (…;;)`) couvre déjà
un pas arbitraire ; ce qui manque est la forme `of`. À trancher avec la question
de syntaxe `for` vs `while` (mot-clé `of`, parenthèses) que §15.5 laisse ouverte.

**Où** : `crates/0-base/axle_ast/src/pattern.rs` (`ForPattern`, variante
`Destructure`), `crates/1-frontend/axle_parser/src/statements/loops.rs`
(`finish_for_of`), `crates/2-sema/axle_sema/src/hir_builder/stmt/loops.rs`
(`for_of`), `crates/2-sema/axle_sema/src/hir_builder/stmt/loops/for_of_array.rs`
(`desugar`), `crates/2-sema/axle_sema/src/hir_checks/types/range_check.rs`.
**Docs** : `.claude/docs/sema/checks/range-and-double-await.md` (E0517/E0518) ;
`.claude/docs/errors/codes/ownership-and-bounds.md` (section *Iteration*).
**Repro** : `tests/samples/compile_fail/loops/for_of_collection.axle` (E0517 sur
une collection) et `tests/samples/compile_fail/loops/for_of_int_iterable.axle`.
**Ce qui bloque** : la grammaire du `for` (décision de surface, §15.5). Le
desugar d'un tableau existe déjà ; le reste est une forme nouvelle.
**Garde** : `tests/samples/compile_pass/loops/for_of_static_array.axle` tient
l'itération d'un tableau ; un échantillon `compile_pass` par nouvelle forme.
**Taille** : M.
**Sévérité** : faible (ergonomie ; le contournement est correct).
**Dépendances** : §15.5 (syntaxe `for`/`while`), §251 (labels de boucle).
> **À reconfirmer :** la destructuration `[i, v] of arr` est acceptée par le
> parser (`ForPattern::Destructure`) mais je n'ai pas vérifié si sema la lie
> pour un tableau.

### 292. Aucune constante associée à un type

Le langage n'a **aucune constante associée à un type**. Les bornes d'un primitif ne
s'écrivent ni où elles appartiennent (`i32::MIN`), ni comme méthode d'une valeur, donc
`axle/numeric/math.axle` livre `i32Min()` / `i32Max()` / `f64PositiveInfinity()` /
`f64NotANumber()`, et les maxima non signés n'ont **aucun** nom — ils s'écrivent
`4294967295` ou `~(0 as u32)` (même cause racine que la moitié « constantes nommées »
de §20).

`::` atteint **déjà** un membre statique (`Color::Red`, `Account::MAX_OVERDRAFT`,
`Async::sleep`). Ce qui manque est la résolution d'un nom sur un **type primitif** — un
chantier de résolution de noms, pas de grammaire.

**Repro** : `let m : i32 = i32::MIN;` échoue ; `math::i32Min()` existe
(`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`, `fn i32Min() : i32`).

**Ce que ça ferme** : une dizaine de fonctions libres du stdlib, et l'écriture des bornes
non signées de §20.

**Garde** : un `compile_pass` sur `i32::MIN` / `u32::MAX` / `f64::NAN`, et les fonctions
libres correspondantes retirées dans le même lot.

**Où** : `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle` (`i32Min`, `i32Max`,
`f64PositiveInfinity`, `f64NotANumber`), `crates/2-sema/axle_sema/src/hir_builder/`
(résolution des chemins `Type::NOM`, à étendre aux primitifs).
**Docs** : `.claude/docs/stdlib/numeric.md` (la surface des bornes) ;
`.claude/docs/language/declarations.md` (membres statiques via `::`).
**Ce qui bloque** : un chantier de résolution de noms sur un type primitif — pas de
grammaire. La constante nommée est la même cause que §20 (constantes nommées).
**Taille** : M.
**Sévérité** : faible (ergonomie ; les fonctions existent).
**Dépendances** : §20 (entiers non signés).

---

### 293. `mut` sur un paramètre porte deux sens

`mut` gouverne deux canaux distincts : la mutabilité du **binding** (`var n = 0;`)
et la réassignabilité d'un **paramètre** (`fn f(mut x : Point)` / `fn m(mut self)`). Le
cas piégeux est documenté comme tel : `lower_param` stampe `Mutable` sur **tous** les
paramètres, donc `fn f(x : i32) { x = 7; }` compile alors que `let x = 0; x = 7;` est
**E0004** — deux `x` identiques à l'écriture, deux sémantiques opposées, à une ligne
d'écart.

Deux issues, à trancher : renommer le préfixe de propriété (le mot `mut` redevient la
seule mutabilité du binding), ou rendre un paramètre non réassignable comme un `let`
(ce qui a un coût : `args[i] = …` sur un paramètre devient illégal).

**Repro** : `fn f(x : i32) { x = 7; }` compile ; `let x = 0; x = 7;` est E0004.

**Garde** : la décision fixée par un `compile_pass` et un `compile_fail` qui l'encodent.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs` (ligne 57,
`mutability: Mutability::Mutable` sur chaque paramètre), `crates/0-base/axle_common/src/lang.rs`
(`Mutability`), `crates/1-frontend/axle_parser/src/statements/variables.rs`
(`binding_mutability`).
**Docs** : `.claude/docs/language/declarations.md` (trois canaux : propriété, partage,
mutabilité).
**Repro** : `fn f(x : i32) { x = 7; }` — constat vérifié à la lecture : le paramètre
est stampé `Mutable` ; `let x = 0; x = 7;` est E0004.
**Ce qui bloque** : une décision de langage (renommer le préfixe `mut` de propriété,
ou rendre le paramètre non réassignable, ce qui interdit `args[i] = …`).
**Taille** : M.
**Sévérité** : moyenne (deux sémantiques pour un même mot, à une ligne d'écart).
**Dépendances** : §302 (ergonomie de surface).

---

### 297. `drop()` nomme le destructeur par le mot de Rust pour « libérer »

`drop()` est un **destructeur utilisateur** : le compilateur synthétise déjà le nettoyage
par champ, et le corps de `drop()` tourne **avant**. Un développeur venu de Rust lit
`drop()` comme « je libère » — ce qui est faux, et dangereux s'il libère à la main ce que
le compilateur libérera aussi.

`constructor` / `destructor` se répondraient et aligneraient le vocabulaire. C'est une
**rupture** de surface (tout le corpus, `tests/samples` compris), donc à faire dans un
lot avec les autres renommages, précédée d'un choix : `destructor`, `destroy()` ou
`finalize()`.

**Repro** : `drop` est dans la liste plate de
`crates/1-frontend/axle_lexer/src/keywords.rs` ; une classe déclare `drop()` pour son
destructeur.

**Garde** : un `compile_pass` sur la nouvelle orthographe et un `compile_fail` sur
l'ancienne, une fois la rupture faite.

**Où** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`drop` dans `KEYWORDS`),
`crates/1-frontend/axle_parser/src/declarations/structs/class.rs` (`parse_destructor`,
qui lit `drop() { … }`), `crates/1-frontend/axle_parser/src/messages.rs`
(`OrphanAnnotationSite::Destructor`).
**Docs** : `.claude/docs/memory/runtime/destructors.md` (le destructeur utilisateur et
la synthèse par champ).
**Repro** : `class C { drop() { … } }` — le corps tourne avant le nettoyage par champ
(constat vérifié : `parse_destructor` lit `drop`).
**Ce qui bloque** : un choix de nom (`destructor`, `destroy()`, `finalize()`), puis
une rupture de surface qui touche tout le corpus et `tests/samples`.
**Taille** : M.
**Sévérité** : faible (lecture trompeuse ; un double-libre est possible si l'auteur
libère à la main ce que le compilateur libère aussi).
**Dépendances** : §302.

---

### 302. Ergonomie de surface : les propositions de la seconde revue

Une seconde revue, indépendante, a relevé des propositions presque gratuites par rapport
à leur effet, que la première reprend en bloc. Aucune n'est un chantier : ce sont des
décisions de grammaire et de résolution, chacune avec son repro.

| # | Proposition | Effet | Repro |
|---|---|---|---|
| 1 | **Membre implicite `.Variant`** quand le type attendu est connu (`match e.kind { .Quit => … }`) | retire le bruit `Enum::` d'un fichier entier | `match e.kind { .Quit => … }` est une erreur de parse |
| 2 | **Inférence depuis la cible** (`let l : ArrayList<i32> = new ArrayList();`) | la ligne la plus répétée de la doc | `new ArrayList()` sans argument de type est E0001 |
| 3 | **Littéraux de collection** (`[a, b, c]` → `ArrayList<T>` / `HashMap<K,V>`) | le motif `new` + trois `add` disparaît | `let l : ArrayList<i32> = [1, 2, 3];` échoue |
| 4 | **`using`** (TS 5.2) : `using f = open(p);` | retire des paires `let` / `defer` ; E0511 l'accepte comme preuve | `using` ne parse pas |
| 5 | **`! A \| B`** au lieu de `! A, B` | aligne le séparateur sur `T \| null` et `catch e : A \| B` | `fn f() : i32 ! A \| B` ne parse pas |
| 6 | **Dédup des déclarations `extern "C"`** | supprime les symboles suffixés (`malloc.1`) | deux `extern "C"` du même nom dans un crate |

Deux propositions de la même liste sont **déjà au ledger** et ne sont pas dupliquées :
les paramètres par défaut (§253) et la découverte automatique des modules (§254).

**Garde** : un `compile_pass` par proposition retenue, un `compile_fail` pour la forme
refusée.

**Où** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`using` absent de la liste ;
`defer` et `catch` présents), `crates/1-frontend/axle_parser/src/` (patterns de
`match`, types `!`, `new`), `crates/2-sema/axle_sema/src/error/msg/` (E0001, E0511).
**Docs** : `.claude/docs/language/` (surface : `match`, exceptions, types) ;
`.claude/docs/errors/codes/` (E0001, E0511).
**Ce qui bloque** : chaque proposition est une décision de grammaire ou de résolution ;
aucune n'a de prérequis mécanique commun. Le premier geste sans décision : écrire le
`compile_fail` qui fixe la forme refusée aujourd'hui.
> **À reconfirmer :** les repros du tableau ont été rejoués sur le binaire, sauf la ligne 4 (`using`), qui s'appuie sur l'absence du mot dans `KEYWORDS`, pas sur le message
> du parseur.
**Taille** : S à M selon la proposition (1, 5 et 6 sont S ; 2 et 3 sont M ; 4 est M).
**Sévérité** : faible (ergonomie).
**Dépendances** : §253 (défauts de paramètres), §254 (découverte des modules), §300 (`Thread` au prélude), §297 (`drop()`).

---

### §497. Aucun `assert` d'exécution, et la seule primitive d'abandon dur est un `extern "C"` du module `ffi/` 🟡

Abandonner dur un programme (un invariant qu'on ne veut pas voir rattrapé) ne s'écrit qu'avec
`std::ffi::runtime::panicMsg`, une déclaration étrangère brute typée `void`. Les assertions
rattrapables existent (`requireTrue`, `checkState`, `fail` de `std/core/checks` lèvent une
`IllegalArgumentException` ou `IllegalStateException`) ; une assertion qui **ne se rattrape pas**
n'a pas de nom. Les huit assistants de `checks` n'indiquent pas non plus *quand* les appeler.

**Où** : `crates/5-stdlib/axle_stdlib/axle/core/checks.axle`, `crates/4-runtime/axle_runtime/src/exception/panic.rs`.
**Docs** : `.claude/docs/stdlib/core.md` (`std/core/checks`) ; `.claude/docs/stdlib/surface-convention.md`.

**Ce qui bloque** : rien de mécanique. Une décision de surface : `std::sys::panic` (ou `fail`)
et `assert(cond, msg)` par-dessus, et le renommage de `checks` autour de ce que l'appelant
promet. `static_assert` (§73) est l'autre moitié ; un type `Never` (non planifié : un appel en statement à `panicMsg` ou `exit`
clôt déjà son chemin) est ce qui permettrait à l'abandon de tenir une position de valeur.

**Taille** : S. **Sévérité** : ergonomie.

**Garde** : un `compile_pass` qui appelle `assert(true, …)` ; un échantillon qui l'échoue et
sort avec le code d'abandon, sans passer par un `catch`.

---

### §498. `dyn Trait` est un marqueur qui ne change rien au dispatch 🟢

Une valeur typée par un trait se dispatche déjà dynamiquement (RTTI) : le parseur pose un
drapeau `is_dyn` sur le type nommé et rien d'autre ne le lit pour décider d'une émission. Le mot
laisse croire à une distinction (pointeur épais, vtable) que le compilateur ne fait pas, et le
tour utilisateur l'enseigne comme si elle existait.

**Où** : `crates/1-frontend/axle_parser/src/` (la pose du drapeau), `.claude/docs/sema/typing/traits-and-generics/dispatch.md`.
**Docs** : `docs/src/language/generics-and-traits.md` ; `.claude/audit/proposals/codegen/trait-global-vtables.md` (le tableau de vtables qui donnerait un sens au mot).

**Ce qui bloque** : un choix. Soit on livre le pointeur épais (chantier identifié, qui
recoupe `trait-global-vtables`), soit on retire le mot du tour et de l'index des concepts.

**Taille** : S pour retirer, L pour livrer. **Sévérité** : cohérence.

**Garde** : si retiré, un `compile_fail` sur `dyn` ; si livré, un échantillon dont l'IR montre le pointeur épais.

---

### §499. Aucune politique de rupture, et rien ne mesure ce que les ruptures cassent 🟡

Le projet a enchaîné des ruptures sans canal de migration autre que la phrase du `CHANGELOG` :
`Task<T>` vers `Future<T>` et `.join()` vers `await` (0.16), le `let` immuable réaffecté (0.17),
puis trois changements cassants en un jour le 3 novembre 2026 (positions et tailles de
`ArrayList` en `i64`, parseurs stricts, saturation de la date), et `drop p;` en remplacement de
`free(p)`. La bibliothèque vitrine ne compile plus sur `main` (§255). Le corpus d'intégration est
interne : **personne ne sait combien de programmes externes ces ruptures cassent**.

**Où** : `CHANGELOG.md` (rubrique `Breaking`), `crates/6-tools/axle_cli/src/` (aucune commande de migration).
**Docs** : `.claude/audit/decisions/README.md` (le registre où la décision se consigne).

**Ce qui bloque** : une décision à écrire avant la prochaine vague cassante : gel de la surface,
avertissement daté avant rupture, ou `axle migrate --from <version>` pour les ruptures
mécaniques (`Task<T>` vers `Future<T>`, `.join()` vers `await` en sont). Et une mesure à
faire d'abord : compiler `tests/programs/` et les bibliothèques externes connues contre la
version précédente et la suivante.

**Taille** : M (la mesure), L (`axle migrate`). **Sévérité** : confiance des utilisateurs.

**Garde** : chaque entrée `Breaking` du `CHANGELOG` porte sa phrase de migration ; la mesure est
rejouée avant de fermer une vague.

---

### §472. Les constats de la revue RFC-AXLE-2026-11 (surface du langage)

Une troisième revue indépendante — audit statique de doc.axle-lang.dev, v0.18.3,
sans exécution du compilateur (fiche source :
[`../audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf`](../audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf)) —
a relevé 26 constats de cohérence syntaxique et d'ergonomie, lus au prisme d'une
seule question : pour un même besoin, le langage offre-t-il un seul idiome ? Sa
thèse : aucun choix n'est fatal isolément ; leur somme fait que « venir de Java,
TypeScript ou Rust » ne dispense d'aucun désapprentissage. Le socle (match
exhaustif, nullabilité opt-in, ensembles d'erreurs `: R ! E`, defer,
try-with-resources) n'est pas remis en cause.

Comme pour la seconde revue (§302), la parole d'une review ne compte pas, le
fichier qu'elle cite compte : quatre constats ont été revérifiés contre la source du
jour (les codes E0761 et E0517, le protocole « value; » du catch, la résolution
des modules par segment final) et tiennent tous en 0.19. Les autres portent le marqueur d'en bas.

| PDF | Constat | Sévérité | Repro (forme refusée ou surprenante aujourd'hui) | Ledger |
|---|---|---|---|---|
| I-01 | `==` refuse encore un tuple et un `T[N]` (E0761), et `i32 == u32` (E0001) ; `i64 == f64` arrondit l'entier | 🔴 | `9007199254740993 == 9007199254740992.0` → vrai ; voir §582 | nouveau |
| I-02 | `==` convertit silencieusement ses opérandes (« converts operands, widening, nullable payloads ») | 🟠 | `let n : i64 = 1; let m : i32 = 2;` puis `n == m` passe par widening silencieux | §5.7 |
| I-04 | Le deux-points porte au moins sept rôles, et deux conventions d'espacement cohabitent (params `a : i32`, labels `(w: i32)`) | 🟠 | `fn clientSize() : (w: i32, h: i32)` — les deux orthographes dans une signature | nouveau |
| I-06 | La liste après le nom déclare trois choses selon le mot-clé : base d'abord (class), backing d'abord (enum), base (exception) | 🟡 | `enum Level : i8, Area { … }` — le premier élément change de nature | nouveau |
| I-07 | Deux protocoles d'instanciation : `new Texture(128)` obligatoire, `throw new NotFound(path)` refusé | 🟡 | `throw new NotFound(path);` → E0001 | nouveau |
| I-08 | Visibilité par défaut divergente : un membre de struct non marqué est visible dans tout le fichier, un membre de class est privé | 🟡 | `struct Vec2 { x : i32; y : i32; }` — x, y visibles dans tout le fichier | §294 |
| I-10 | `if` est une instruction, pas une expression ; le choix d'une valeur passe par `?:` ou un match à deux bras | 🟠 | `let x = if (c) { a } else { b };` ne s'écrit pas | §71 (voisin) |
| I-11 | `for…of` refusé sur string, itérateur typé par trait — deux refus là où les ranges sont « first-class values » | 🟠 | `for (c of s) { }` → E0517 | §230 (voisin) |
| I-12 | `break` / `continue` non labellisés : sortir de deux boucles passe par un drapeau booléen | 🟡 | `outer: for … { break outer; }` ne parse pas | §251 |
| I-13 | Backticks et guillemets lexent le même jeton et interpolent tous deux `${…}` ; le backtick n'apporte que le multi-ligne | 🟢 | `` println(`hi ${name}`) `` identique au guillemet | nouveau |
| I-14 | Payload d'enum : refuse struct, tuple, tableau fixe, vecteur et l'enum portant payload — pas d'ADT récursif, donc pas d'AST | 🔴 | `enum Expr { Num(f64), Add(Expr, Expr) }` → E0001 | §78, §84 |
| I-15 | `@derive` refusé sur une classe, un struct ou un enum générique, sur une exception, et `Ord` / `ToString` / `Clone` sur un struct ou un enum ; `Eq` / `Hashable` sur un struct ou un enum ne postent pas la conformité au trait (`K : Hashable` d'un struct n'est pas satisfait) | 🟠 | `@derive(Ord) struct P { x : i32; }` → erreur du parseur | nouveau |
| I-16 | Labels d'arguments figés (E0745), pas de valeurs par défaut, surcharges de constructeurs ambiguës (E0774) | 🟠 | `checker(cells: 1, size: 2)` → E0745, bien que tout soit labellisé | §253 (défauts) |
| I-17 | Le même hors-bornes emprunte quatre canaux : `a[i]` abort (non rattrapable), `get` → `T \| null`, `set` → `bool`, `removeAt` → exception vérifiée | 🟠 | `xs.removeAt(10)` lève là où `xs.get(10)` rend null | nouveau |
| I-18 | Le handler d'un `expr catch` doit finir par une instruction-valeur (`value;`), signalée par E0001 générique | 🟡 | `parse(text) catch _ { println("err"); }` → E0001 | nouveau |
| I-21 | `mut` marque trois contrats (binding réassignable, paramètre écrit par le callee, récepteur) ; ce que mute `mut p` sur une struct copiée par valeur n'est pas écrit | 🟡 | `fn translate(mut rect : Rectangle, …) { rect.w = …; }` | §293 |
| I-23 | Lambdas bridées : captures scalaires et `Shared` seulement ; self (E0700), capture owning (E0731), écriture dans une capture (E0733), spawn/await (E0734), pas d'async lambda | 🟠 | `let g = () => self.value;` → E0700 | §3.5 |
| I-24 | Les orthographes courtes de modules se résolvent par unicité globale du segment final : une version de la stdlib peut casser un import sans qu'aucune ligne locale n'ait changé | 🟡 | `use std::math;` résout `std::numeric::math` aujourd'hui, E0014 le jour d'une collision | nouveau |
| I-25 | E0001 est un code fourre-tout : huit diagnostics au moins (non-exhaustif, bornes mixtes, payload refusé, garde non booléenne, handler sans valeur, downcast non prouvé, …) | 🟡 | Chercher E0001 dans la doc ne mène à rien d'unique ; aucun texte d'aide stable pour les éditeurs | nouveau |
| I-26 | Trois grammaires d'arguments d'annotation : positionnel (`@derive`), nom-colon (`@vectorize(width: 4)`), nom-égal (`@link(symbol = "write")`) | 🟢 | `@link(symbol = "write")` contre `@vectorize(width: 4)` | nouveau |

La revue en comptait vingt-six ; I-05 (`self` explicite) est tranché (il le reste, `.claude/audit/decisions/`) ; I-20 (`malloc` comme orthographe du tableau) et I-22 (deux
vocabulaires pour `Shared`) sont livrés (`new T[n]`, `share` / `unshare`) et retirés, comme I-03 (la division flottante suit l'IEEE-754), I-09 (une
constante se calcule à partir d'autres constantes) et I-19 (un appel qui ne
revient pas clôt son chemin). Onze constats sur vingt sont nouveaux au ledger ;
les neuf autres ont déjà
leur entrée — dont deux seulement voisines (§71, §230) — et le renvoi ci-dessus
suffit : ne pas les dupliquer. La revue range
elle-même les remédiations en trois phases : corrections de documentation
immédiates (l'espacement des annotations, une page « Equality » unique, E0001
décliné en codes nommés), évolutions additives pour la série 0.x en commençant par
I-14 — c'est le constat qui conditionne les usages réels du `match` — puis
l'égalité (I-01/I-02) et l'unification des canaux d'erreur (I-17), cassantes
réservées à v1.0, la seule fenêtre où elles sont gratuites.

**Ce qui bloque** : chaque constat est une décision de grammaire, de résolution ou
de stdlib — aucune n'a de prérequis mécanique commun, et les cassantes attendent
l'arbitrage v1.0. Le premier geste sans décision : écrire le `compile_fail` qui
fixe la forme refusée aujourd'hui, comme pour §302. Les deux critiques ont chacune
une entrée qui porte déjà l'analyse de représentation (§78) et le plan de
modernisation (§84) : c'est là qu'il faut travailler, pas ici.

**Garde** : un `compile_pass` par forme retenue, un `compile_fail` par forme
refusée ; pour I-17, un test stdlib qui refuse qu'une même condition d'erreur
traverse deux canaux.

**Où** : `crates/1-frontend/axle_parser/src/` (I-10, I-11, I-12, I-13, I-16,
I-18), `crates/2-sema/axle_sema/src/error/` (I-01, I-02, I-25),
`crates/2-sema/axle_sema/src/hir_builder/passes/use_tree.rs` (I-24),
`crates/5-stdlib/axle_stdlib/axle/collections/` (I-17),
`docs/src/language/tour.md` et les neuf pages qu'il expansse (la moitié des
remédiations de la phase 0 sont de la doc).
**Docs** : `.claude/docs/language/` (la surface : `match`, enums, exceptions),
`.claude/docs/errors/codes/` (E0001, E0517, E0761, E0772).
> **À reconfirmer :** l'audit est statique et porte la v0.18.3 ; la review du
> 2026-10-14 avait 11 constats faux sur 31 contre la source du jour. Quatre sont
> revérifiés ici (voir l'introduction) ; les onze « nouveau » ne le sont pas
> un à un — chacun l'est au moment où on travaille dessus, par son `compile_fail`.
**Taille** : S à L selon le constat (I-14 est déjà coté M à L sous §78 ; I-23 est
L ; la moitié des cassantes sont S).
**Sévérité** : deux critiques (I-01, I-14), huit hautes, le reste moyen ou bas.
**Dépendances** : §78, §84 (I-14), §3.5 (I-23), §251 (I-12), §253 (I-16),
§293 (I-21), §294 (I-08), §5.7 (I-02), §71 (I-10), §230 (I-11),
§302 (la seconde revue, mêmes règles de garde).

---

### 483. Un motif de `match` refuse un `struct` valeur alors que la classe marche

`match p { P { x: v, y: _ } => v }` sur un `struct` valeur rend **E0776**
(« a value-type struct has no pointer for the pattern to read through ») ;
le même motif sur une `class` compile. Le `let (a, b) = pair` déstructure un
tuple, mais `match pair { (x, y) => … }` est une erreur de parse (le motif de
tuple est §112).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`
(le motif de struct lit les champs à travers un pointeur),
`crates/1-frontend/axle_parser` (pas de forme produit dans `Pattern`).

**Docs** : `.claude/docs/language/patterns.md`, `.claude/docs/sema/` (match).

**Repro** :
```axle
struct P { x : i32; y : i32; }
class  Q { pub x : i32; pub y : i32; constructor() { self.x = 1; self.y = 2; } }
fn main() : i32 {
    let p = P { x: 1, y: 2 };
    let a = match p { P { x: v, y: _ } => v };   // ✗ E0776
    let q = new Q();
    let b = match q { Q { x: v, y: _ } => v };   // ✓
    return a + b;
}
```

**Ce qui bloque** : le lowering d'un motif de struct doit lire les créneaux
inline (ou copier la valeur) au lieu de déréférencer un pointeur. Le motif de
tuple (§112) reste indépendant : sa règle de couverture est le bloqueur.

**Garde** : un `compile_pass` qui déstructure un `struct` valeur dans un `match`,
et un `compile_fail` pour le motif de tuple tant que §112 n'est pas livré.

**Taille** : M. **Sévérité** : moyenne (motif naturel refusé).

**Dépendances** : §112 (motif de tuple), §83 (propriété d'un champ typé trait).

### 484. Surface mémoire : ce qui reste après `share` / `unshare` / `new T[n]`

`share`, `unshare`, `downgrade`, `upgrade` et `new T[n]` sont livrés, `malloc`
est sorti du vocabulaire utilisateur (`E0001`) et `new shared` ainsi que les
formes statiques `Shared::*` / `Weak::upgrade` n'existent plus. Restent :

- **Le marqueur `own x` au site d'appel** : décidé comme supprimé (une valeur
  possédée l'est déjà ; `own` reste un contrat de paramètre). Il est encore
  accepté par le parseur.
- **`own` sur un paramètre `Shared<T>`** : devrait être une erreur, la
  transition se dit `unshare`.
- **`new T[n](v)`** : la forme avec remplissage, qui demande un drop des
  éléments écrasés quand `T` possède quelque chose.
- **`drop a;` sur un `new T[n]` d'éléments possédants** : libère le buffer sans
  passer par les destructeurs des éléments (les éléments se libèrent par leur
  propre `drop`).

**Garde** : un `compile_fail` par refus ci-dessus.

**Taille** : M. **Sévérité** : surface (décision de langage).

**Dépendances** : aucune.

---

### 486. Un cycle de références fortes `Shared<T>` n'est pas détecté

**Non implémenté.** Un cycle fait uniquement d'arêtes `Shared<T>` fuit son
stockage et rien ne le signale : couper l'une des arêtes par un `Weak<T>` est
le travail de l'auteur. La règle d'écriture est qu'une référence qui remonte
vers le propriétaire (enfant vers parent, observateur vers sujet, cache vers
source) est faible.

Une détection serait une analyse sema sur le graphe des champs `Shared<T>` des
classes : une composante fortement connexe de champs forts est un cycle
possible, à signaler sauf si une arête est `Weak<T>` ou nullable et rompue.

**Repro** : deux classes dont chacune a un champ `Shared<Autre>`, liées l'une à
l'autre ; `ALLOC_BALANCED` échoue, sans diagnostic.

**Garde** : un `compile_fail` sur le cycle direct de deux classes, plus un
`compile_pass` du même graphe avec une arête `Weak<T>`.

**Taille** : M. **Sévérité** : fuite mémoire silencieuse.

---

### 487. Une classe atteignable par deux threads seulement via une globale garde un refcount non atomique

L'élection « thread-local » d'une classe `Shared` lit les signatures et les
graphes de champs, pas les variables globales.

**Repro** : une classe `Shared` créée dans un thread, rangée dans une globale,
manipulée depuis un second thread. Son compteur est un `load`/`add` simple et
non un `lock`-préfixé : course sur le compte, donc double libération possible.

**Garde** : un `compile_pass` `ALLOC_BALANCED` à deux threads par une globale,
qui doit passer atomique une fois les graines de `thread_locality` étendues
aux globales.

**Taille** : M. **Sévérité** : corruption mémoire.

---

### 488. Une tâche qui se parque en tenant un verrou n'est vue par personne

Une tâche qui se parque tenant un verrou dont une tâche du même carrier a
besoin laisse ce carrier tourner sans progresser, et rien ne le détecte.

**Repro** : deux tâches sur un carrier, la première prend un `Mutex` puis
attend un `await`, la seconde demande le même `Mutex`.

**Garde** : un sample qui doit soit se terminer, soit être refusé à la
compilation.

**Taille** : M. **Sévérité** : blocage silencieux.

---

### 485. Range types, analyse numérique et itération multidimensionnelle

Proposition de conception ajoutée au dépôt le 2026-11-06. Plan complet :
[`../audit/proposals/types-and-contracts/range-types-and-multidimensional-iteration.md`](../audit/proposals/types-and-contracts/range-types-and-multidimensional-iteration.md).

**Statut : proposition, rien n'est construit.** Le plan couvre sept phases :

1. **Range types** — bornes dans les primitifs (`i32<0..100>`), validation,
   vérification runtime quand la valeur n'est pas prouvée, propagation simple.
2. **Numeric analysis** — intervalles sur les opérations, raffinage dans les
   branches, mutations, débordements, congruences/multiples, parité, premières
   relations.
3. **Interprocedural** — résumés de fonctions, propagation aux call sites,
   métadonnées intermodules, contrats.
4. **Loop analysis** — intervals et congruences des indices, nombre d'itérations,
   invariants, élision des bounds checks.
5. **Multidimensional for** — produit cartésien de ranges, pas indépendants,
   ordre de parcours défini par le langage, représentation HIR dédiée.
6. **Multidimensional types** — `Vector<T,N>`, `Matrix<T,R,C>`,
   `MatrixView<T>`, `Tensor`, dimensions statiques et dynamiques cohérentes.
7. **Advanced optimizations** — interchange, tiling, fusion, SIMD, unrolling,
   localité, parallélisation sous conditions de dépendances.

**À ne pas reconstruire** — le plan recoupe des mécanismes déjà présents :

- `hir_analyses::bounds` (value-range), `hir_analyses::relational` et les
  domaines du kernel (`intervalles`, `différences`, `congruences`) : la phase 2
  est une **extension** de ces domaines, pas un second moteur.
- `loop_bounds_hoist` et l'analyse de bornes au lowering : l'intervalle de la
  variable `for (i of 0..n)` est déjà inféré.
- `new T[n]` (commit `02de94eb2`) : le buffer dynamique de la phase 6 existe.
- `refinement-contracts.md` : `@requires` / `@ensures` couvrent le §4.4 du plan.

**Trois décisions de surface à prendre avant la phase 1** :

1. **Bornes vs génériques.** `i32<0..100>` se parse comme `i32` appliqué à des
   arguments génériques. Choisir une orthographe non ambiguë (`i32 range 0..100`,
   `i32[0..100]`, ou un `where`) et la figer par `compile_pass` / `compile_fail`.
2. **`for` multidimensionnel.** `for (x, y) of (0..w, 0..h)` : décider si le
   tuple de ranges est un itérable natif ou une forme dédiée, et écrire l'ordre
   de parcours (dernier axe contigu) dans la spec.
3. **Const generics.** `Matrix<T, R, C>` et `Tensor<T, …>` exigent des
   paramètres de dimension au niveau du type ; Axle n'a que des génériques de
   type. Prérequis de la phase 6, pas un détail.

**Autres points de surface** : `usize` n'existe pas (`u64`/`i64`) ; `for i in`
n'est pas la syntaxe Axle (`for (i of …)`) ; le `step` n'existe pas ; les
bornes inclusives du plan doivent être alignées sur la convention `..`/`..=`
déjà retenue par les ranges Axle.

**Ce qui bloque** : la décision de syntaxe des bornes (1), puis la phase 1 est
locale (type system + vérification de constante + check runtime). La phase 6
est bloquée par les const generics. La phase 5 par la représentation HIR d'un
`for` multidimensionnel (aujourd'hui le `for…of` est abaissé en boucle simple).

**Garde** : un `compile_pass` / `compile_fail` par forme (borne valide, borne
impossible, valeur prouvée sans check, valeur inconnue avec check), puis un
sample par phase ; les invariants de propagation (intervalle de `a + b`,
raffinement de branche, congruence de `a / 2`) sont des tests d'analyse, pas
des samples d'exécution.

**Taille** : L. **Sévérité** : surface (décision de langage).

**Dépendances** : §112 (motifs de tuple, pour la déstructuration
multidimensionnelle), §230 (`for…of`), §484 (surface mémoire et stockage des
matrices), `../audit/proposals/types-and-contracts/refinement-contracts.md` (contrats).

### §847 — Une chaîne garde tel quel un échappement inconnu, et `${` ne s'écrit pas littéralement 🟢

```axle
println("a\qb");      // affiche a\qb : une faute de frappe (\q pour \t) devient du texte
let x = 2;
println("\${x}");     // affiche \2 : `\$` n'est pas un échappement, le trou s'ouvre quand même
```

Un `char` refuse tout échappement qu'il ne connaît pas (erreur de lexeur) ; une chaîne le garde
tel quel. C'est un choix écrit (`.claude/docs/language/types.md`, « An escape names a character
or is refused ») et figé par `test_unescape_string_unknown_escape_is_kept_as_written`
(`crates/1-frontend/axle_lexer/src/literals.rs`). Il a deux conséquences :

- une faute dans un échappement passe sans diagnostic ;
- aucune forme n'écrit `${` littéral dans une chaîne. Le contournement est `"$" + "{x}"`.

**Ce qui bloque** : une décision de langage, entre deux voies qui peuvent se combiner :

| Voie | Effet | Coût |
|---|---|---|
| refuser un échappement inconnu dans une chaîne, comme dans un `char` | la faute devient une erreur ; `"\${x}"` est refusé, ce qui renvoie au contournement | aucune syntaxe ; compter avant les `\` du corpus suivis d'un caractère hors de la liste |
| ajouter `\$` aux échappements | `"\${x}"` écrit `${x}` | une forme nouvelle, à approuver |

**Où** : `crates/1-frontend/axle_lexer/src/literals.rs` (`unescape_string`),
`.claude/docs/language/types.md`, `docs/src/language/tour.md` (chaînes).

**Garde** : le test de lexeur ci-dessus inversé selon la voie retenue ; un `compile_fail` sur
`"a\qb"` si l'échappement inconnu est refusé.

**Taille** : S. **Sévérité** : 🟢 (surface ; aucune faute de compilation).

### §852 — Affecter une valeur non nulle ne rend pas la variable non nulle 🟢

```axle
var n : i32 | null = null;
n = 7;
let s = n.toString();   // E0001 « the binding is not proven non-null in this scope »
n ??= 7;
let t = n.toString();   // même refus
```

La preuve de non-nullité (`null_scope`) ne s'apprend que d'un test : `if (x != null)`, ou le
`else` d'un `if (x == null) return`. Une affectation ne fait que l'**effacer**, quand la valeur
peut être nulle (`invalidate_null_narrowing`,
`crates/2-sema/axle_sema/src/hir_builder/expr/assignment/narrowing.rs`). `??=` passe par la même
porte (`logical_compound`, `assignment/compound.rs`) : sa valeur, `n ?? 7`, est non nulle par
construction, mais rien ne marque la variable. L'opérateur dont le seul rôle est de rendre une
variable utilisable la laisse aussi inutilisable qu'avant.

**Ce qui bloque** : la règle de portée de la preuve.

- Une affectation dans une branche ne prouve rien après la jonction, si l'autre chemin ne l'a pas
  faite.
- La preuve doit tomber au retour d'une boucle, et sur toute écriture possiblement nulle (ce
  second point est déjà tenu).
- Un appel qui prend la variable en `mut` peut la remettre à `null`.

La preuve s'écrit dans le cadre de l'affectation, avec la discipline qu'applique déjà un test.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/assignment/{narrowing,compound}.rs`,
`crates/2-sema/axle_sema/src/hir_builder/expr/leaves/identifier.rs` (`nullable_smart_cast`).

**Docs** : `.claude/docs/sema/typing/type-narrowing.md`.

**Garde** :

- un `compile_pass` pour `n = 7; n.toString()` et pour `n ??= 7; n.toString()` ;
- un `compile_fail` où une seule branche affecte une valeur non nulle avant une lecture après la
  jonction ;
- un `compile_fail` où un appel `mut` sépare l'affectation de la lecture.

**Taille** : S à M. **Sévérité** : 🟢 (refus d'un programme sûr, contournable par un test).

---

## Exceptions et erreurs

Le modèle d'échec : capture `!`, cause d'une exception, transport de l'échec dans le flot de valeurs, familles d'erreurs, déroulement strict.

### 263. L'échec doit voyager dans le flot de valeurs, plus dans un état par thread 🟠

Le transport en valeur est en place (tag dans le retour, `{ ptr, class id }` dans
un enregistrement qu'appartient à l'appelant, plus d'appel runtime sur ce chemin,
et un `try` qui ne relance rien n'a plus de queue de relance). Ce qui reste, et
qui garde `axle_has_exception` vivant — 99 à 148 appels dans voxel-axle de O1 à
O3, mesurés :

- **Les appelés qui ne peuvent pas porter le tag** : la stdlib (le blob
  bitcode est compilé depuis *son* programme, donc sans le `address_taken` d'un
  binaire ; `has_internal_linkage` le tient hors du transport), ses natifs
  `#[axle_native]` (`process_argAt`, `stringToI64`… dont la signature C ne porte
  pas de tag), les constructeurs, les destructeurs, `await` / `join` / `spawn`,
  les lignes de dispatch et les valeurs de fonction. Chacun garde la sonde de la
  slot ; le passage d'un transport à l'autre se fait à deux endroits
  (`emit_failure_exit`, `FailureSource`).
- **Le tag est un bit.** Le `switch` sur un tag dense n'est pas fait : un `throw e`
  d'une variable attrapée ne connaît pas sa classe statiquement, donc le
  gestionnaire se choisit par l'identifiant de classe que porte l'enregistrement.
  LLVM transforme la chaîne d'`icmp` en `switch` de lui-même.
- **La frontière C n'abandonne pas encore** : une exception Axle peut traverser une
  frame C et laisser les nettoyages des frames franchies. Non commencé.
- **Les porteurs dynamiques** : l'enregistrement d'une frame de coroutine est un
  `alloca` de la fonction de reprise ; il ne survit pas à une suspension. Le jour
  où un payload devra être tenu à travers un `await`, il lui faut un champ de la
  frame. Non commencé.
- **`await` ou `spawn` dans un `try` force `Possible`** : leur échappée est « sans
  nom », qu'aucune clause ne couvre. Nommer l'ensemble déclaré de l'appelé
  attendu rendrait la queue de relance supprimable là où le code asynchrone en a
  le plus besoin.

**Garde** : par étape, un échantillon qui **compile et s'exécute** — un désaccord
de convention ne se voit pas dans l'IR, il se voit en crash.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/unwind.rs`
(`emit_failure_exit`, les deux transports), `crates/3-codegen/axle_codegen/src/labels/`
(le `i1` de `axle_has_exception`), `crates/4-runtime/axle_runtime/src/ffi/marshal/exception.rs`
(la sonde par thread), `crates/5-stdlib/axle_stdlib/README.md` (les sites en sonde).
**Docs** : `.claude/docs/errors/failure-transport.md` (§ *C frame*, ligne « Sites
that cannot carry the failure », et *Not started* pour la coroutine) ;
`.claude/docs/language/exceptions.md`.
**Repro** : un `try` qui appelle une fonction C qui rappelle du code Axle levant une
exception : la reprise après le `throw` traverse la frame C et saute ses nettoyages.
> **À reconfirmer :** le repro exact n'a pas été exécuté ; la ligne 44 de
> `failure-transport.md` le décrit comme silencieux et faux.
**Ce qui bloque** : (1) les appelés qui ne portent pas le tag (stdlib, natifs
`#[axle_native]`, constructeurs, destructeurs, `await` / `join` / `spawn`) ; (2)
le transport d'une frame de coroutine, qui ne survit pas à une suspension (un
payload tenu à travers `await` exige un champ de frame) ; (3) l'abandon à la
frontière C, décision non prise.
**Taille** : L.
**Sévérité** : moyenne (le tag en valeur est en place ; le reste est une
correction de frontière et de coroutine).
**Dépendances** : §257 (cause des exceptions), §6.12 (LLVM-EH stricte), §15.4 (async).

---

### 6.12 LLVM-EH stricte (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

- **Où** : `crates/3-codegen/axle_codegen_kernel/src/builder/symbol.rs` (`has_eh_pad`), `crates/3-codegen/axle_codegen_kernel/src/builder/instruction.rs` (`is_eh_pad`), `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/` (le polling MVP).
- **Docs** : `.claude/docs/codegen/` (exceptions polling MVP), `.claude/docs/exceptions/`.
- **Ce qui bloque** : inkwell n'expose pas `build_catch_pad` / `build_catch_switch` / `build_cleanup_pad` ; le noyau sait déjà reconnaître les funclets, ce qui n'est pas une émission.
- **Garde** : un test MSVC qui échoue sans le funclet (exception propagée à travers un `finally`).
- **Taille** : L.
- **Dépendances** : version d'inkwell, ou appel direct via `llvm-sys`.
- > **À reconfirmer :** la version d'inkwell de la branche courante n'a pas été vérifiée ; le prérequis reste tel que décrit.

### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source (retired) : `.claude/audit/ (retiré)`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `!` error set
(consumes the set, so callers don't need their own `!` clause).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

**⚠ Design decision required before any HIR/codegen work — this
chantier contradicts the shipped language model.** `.claude/docs/language.md`
(the Philosophy section) now states the settled position:
`Option` is `T | null` and `Result` is `T ! E`, both **surface
spellings over the polling exception machinery, not first-class value
types** — "no `Result<T, E>` / `Option<T>` types are synthesised by
sema". `expr!`-capture requires the opposite: a real `Result`/`Option`
*value* the outcome is stored into, i.e. new `HirType` value-type
variants. So the chantier is a language-design reversal, not a pure
addition. It must not be implemented until someone re-decides that Axle
grows value-level `Result`/`Option`; if the settled "spellings only"
position holds, this chantier is closed as *won't-do* and the `expr!`
surface stays reserved-and-rejected (below).

**Groundwork landed (parser reserves the surface).** The `expr!`
postfix is now recognised and rejected with a signposted diagnostic
instead of the generic "expected `;`" a bare trailing `!` produced.
Prefix `!` (logical not, consumed in `parse_prefix`) and `!=` (a single
`NotEqual` token) are untouched; a `Token::Not` reaching the postfix
loop is always a trailing `!`.

**Full implementation trace (when/if the design reversal is approved).**

1. **Lexer** — no change. `!`→`Token::Not`, `?`→`Token::Question` already
   exist; `expr!` is a parser-level postfix, not a new token.
2. **Parser** — replace the reservation with real production: in the
   `parse_expression_bp_inner` postfix loop, on a trailing `Token::Not`
   emit `ExpressionKind::Capture(Box<Expression>)` (new AST variant in
   `axle_ast::expression::mod.rs`, next to `CatchExpr`).
   Binding power: postfix-tight, the slot `PostIncrement` / `PostDecrement`
   hold, tighter than any infix, so `f()! + 1` captures `f()` only. Reject a `Capture` whose inner cannot
   throw at sema, not parse (the parser cannot know the error set).
3. **HIR data** — add `HirExprKind::Capture(Box<HirExpr>)`
   (`axle_hir::expr::mod.rs`) and the two value types
   `HirType::Result(Box<HirType>, Box<HirType>)`,
   `HirType::Option(Box<HirType>)` (`axle_hir::ty::mod.rs`). Each new
   `HirType` variant must be threaded through the exhaustive siblings:
   `ty/classify.rs`, `ty/dimension.rs` (layout: a `Result` is a tagged
   `{ i1 tag, union<T,E> }`; an `Option` reuses the `Nullable` layout or
   a `{ i1, T }` tag), `ty/peel.rs`, `ty/tier.rs`, the `HirVisit*`
   walkers, `build/type_id_rewrite.rs`, and — schema-breaking — the
   `stdlib_metadata::HirTypeRef` mirror (append variants at the end,
   bump `CURRENT_SCHEMA_VERSION`, add the `HirType↔HirTypeRef`
   conversions).
4. **Sema** — a new `hir_builder/expr/ctrl/capture.rs` lowerer for
   `ExpressionKind::Capture`: (a) lower the inner expr; (b) read its
   effective error set (the callee's `HirFunction.throws`, or a direct
   `throw`'s class) — reuse the `may_throw` / `throws` plumbing already on
   `HirFunction`; (c) if empty, E-code "capture of an infallible
   expression" (nothing to capture); (d) stamp `expr.ty =
   HirType::Result(inner_ty, error_ty)` where `error_ty` is the join of
   the error set (single family → that class; several → a common
   supertype or a synthesised sum, which is where PROP-045 enums-with-data
   is needed). The capture **consumes** the error set: the enclosing
   function no longer needs those families in its own `!` clause, so the
   E0005 non-silence check (`hir_checks/exception_check.rs`) must treat a
   `Capture` as a catch-scope boundary for its inner families (push the
   captured set, pop after). This is the one shared file with the
   exception-ownership world — coordinate.
5. **Codegen** — `HirExprKind::Capture` gains a dispatcher arm
   (`hir_codegen/expr/dispatcher.rs`, exhaustive) routing to a new
   lowerer that reuses the try/catch landing-pad machinery
   (`hir_codegen/exceptions/**`, owned by another agent): emit the inner
   call under a poll/landing-pad, on the ok-path store `{ tag=Ok, value }`
   into the `Result` slot, on the caught-path store `{ tag=Err, exc }`.
   No re-derivation — the error set and result type are read off the
   stamped `expr.ty` (CONV-001).
6. **Stdlib** — `axle/core/result.axle` + `axle/core/option.axle` giving
   `isOk`/`isErr`/`unwrap`/`map`/…; these need `match` sub-patterns
   (PROP-047) to destructure the tag safely.
7. **Tests** — promote the `compile_fail` reservation sample to
   `compile_pass` capture samples (ok-path value, err-path capture, error
   set consumed so the enclosing fn needs no `!`), a `compile_fail` for
   `Capture` of an infallible expr, and a cross-pass invariant that a
   captured error set no longer triggers E0005.

Overlap: step 4 (E0005 catch-scope) and step 5 (landing-pad) touch the
exception machinery owned by the exception-ownership agent — the shared
files are `hir_checks/exception_check.rs` and `hir_codegen/exceptions/**`.

- **Où (état vérifié)** : le réservoir existe — `crates/1-frontend/axle_parser/src/messages.rs` (`ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`) et `crates/1-frontend/axle_parser/src/expressions/tests.rs` (`postfix_bang_on_identifier_is_rejected_as_capture`). Aucune variante `Capture` n'est trouvée dans `axle_ast` ni `axle_hir` (`HirExprKind`, `HirType::Result` / `Option`).
- **Docs** : `.claude/docs/language.md` (Philosophie : `Option` = `T | null`, `Result` = `T ! E`), `.claude/docs/exceptions/`.
- **Ce qui bloque** : une décision de conception, pas du code. Tant que « spellings only » tient, le chantier est clos en `won't-do` et le `expr!` reste rejeté.
- **Garde** : le test `postfix_bang_on_identifier_is_rejected_as_capture` tient le refus ; si la décision est prise, les `compile_pass` de capture listés à l'étape 7.
- **Taille** : L (étapes 2 à 7).
- **Dépendances** : PROP-045 (enums à données), PROP-047 (sous-motifs), `hir_checks/exception_check.rs` partagé avec la propriété des exceptions.
- > **À reconfirmer :** la phrase « `.claude/docs/language.md` » est citée par l'entrée ; `language.md` n'a pas été relu pour cette citation.

### 257. Un wrap d'exception perd la cause, et rien ne convertit à la propagation

Les deux gestes qui font vivre un modèle d'erreurs au quotidien manquent, et ils
se cumulent.

**1. Aucun chaînage.** `Exception` n'a que `message` : `cause` n'existe ni dans
la hiérarchie (`axle/lang/lang.axle`, `axle_runtime/axle/`) ni dans le runtime.
L'idiome de wrap documenté est donc une perte volontaire
(`docs/src/errors/error-handling.md` : *« the original `IOException` is not
reachable from the wrapper — carry its message in the new one »*) :

```axle
catch e : IOException {
    throw ConfigParseException(0, "io error: " + e.message);
}
```

**2. Aucune conversion à la propagation.** `?` n'est pas effacé *vers* une
conversion : l'obligation est portée par l'appartenance à l'ensemble, donc
passer d'un `! Io` à un `! App` exige un `try`/`catch` **par frontière** :

```axle
fn read(p : string) : string ! Io { … }
fn f(p : string) : string ! App { return read(p); }
```

→ `E0005: call to read may raise Io, which is neither caught nor declared…`
(mesuré). La forme la plus courte qui existe est d'une ligne —
`return read(p) catch e { throw App(1, "io: " + e.message); };` (mesurée) — mais
elle **remplace** au lieu de convertir, donc elle paie la perte du point 1.

**Ce que ça bloque, et c'est le vrai sujet.** Sans conversion, la seule façon de
ne pas énumérer une erreur jusqu'en haut est d'**élargir** la signature. Les deux
soupapes existent et fonctionnent (mesurées) : `! Exception`, et
`! RuntimeException` qui couvre les neuf classes de la famille d'un seul nom —
mais aucune n'est écrite dans les pages publiques. Un langage dont le modèle
existe pour porter le type de l'échec finit donc par récompenser `! Exception`,
qui le détruit : la perte est dans la signature (le `catch` en aval garde le
type — mesuré), mais c'est la signature qui documente.

**Pour le fermer** : un champ `cause : Exception | null` sur `Exception`, posé
par le constructeur (`super(message, cause)`), **et** une règle de sema qui
signale un `catch` construisant une exception **sans** y passer `e` — sans quoi
un wrap qui transporte le contexte et un wrap qui le détruit restent
indistinguables. La conversion à la propagation (`?` + quelque chose comme
`From`) vient **après** la détection d'ambiguïté de surcharge (§5.12), et c'est
le même préalable que §77.

**Corollaire indépendant, à prendre dans le même lot** : `panicMsg` est
`: void`, et la langue n'a pas de type `Never`, donc une assertion d'invariant ne
peut pas tenir une position de valeur (`let v = ok() catch e { panicMsg(…) };`
est refusé, et un bras de `match` doit fabriquer une valeur bidon).

**Garde** : un `compile_pass` qui wrap et relit la cause sur trois niveaux ; un
`compile_fail` sur un `catch` qui construit sans transmettre `e`.

**Où** : `crates/5-stdlib/axle_stdlib/axle/lang/` (la hiérarchie `Exception`, sans
champ `cause`), `crates/5-stdlib/axle_stdlib/axle/ffi/runtime.axle` (`panicMsg`,
déclaré `: void`), `crates/2-sema/axle_sema/src/error/msg/` (les messages de
`throws` / `catch`, à étendre pour la règle « catch sans transmettre e »).
**Docs** : `.claude/docs/language/exceptions.md` et
`.claude/docs/errors/failure-transport.md` (le modèle d'échec) ;
`docs/src/errors/error-handling.md` (section *Re-throwing*, qui énonce la perte) ;
`docs/src/errors/exception-dispatch.md` (*Limitations*).
**Repro** : le `catch e : IOException { throw ConfigParseException(0, "io error: " + e.message); }`
de `docs/src/errors/error-handling.md` — la cause n'est pas atteignable. Et
`fn f(p : string) : string ! App { return read(p); }` avec `read … ! Io` → E0005
(mesuré sur la page de revue, non re-mesuré ici).
**Ce qui bloque** : un champ `cause` sur `Exception` (sans lui, rien à relire) ;
le préalable de la conversion à la propagation est la détection d'ambiguïté de
surcharge (§5.12), qui est aussi celui de §77.
**Taille** : M pour le champ et la règle de catch ; L pour la conversion.
**Sévérité** : moyenne (le modèle d'erreurs perd le contexte ; la surface publique
encourage `! Exception`).
**Dépendances** : §5.12, §77, §263.

### 301. Les familles d'erreurs « proches du bug » exigent une déclaration

La non-silence est **totale** : `xs.removeAt(i)`, `s.substring(0, 1)`, `argAt`
déclarent `IndexOutOfBoundsException`, donc chaque site d'appel paie un
`! IndexOutOfBoundsException` ou un `try` pour une erreur qui **ne peut pas arriver dans
un programme correct**. C'est la taxe la plus fréquente du langage, et elle porte sur un
bug du programmeur, pas sur une condition.

La proposition est de distinguer **le type d'erreur**, non la classe d'origine :
`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`,
`ClassCastException` ne demandent pas de déclaration ; `IOException` / `ParseException` /
`TimeoutException` / les exceptions utilisateur la gardent. C'est la distinction Java
*checked / unchecked*, posée sur le type — plus simple et plus prévisible.

**Ce qui le bloque** : rien de mécanique — c'est une **décision** qui change la sémantique
de tout programme. Le premier pas, gratuit, est le P2 de §257 : documenter les deux
soupapes (`! RuntimeException` couvre la famille, `! Exception` à une frontière).

**Repro** : `fn f(xs : ArrayList<i32>) : i32 { return xs.removeAt(0); }` → E0005.

**Garde** : un `compile_pass` sur un `removeAt` sans `!`, et un `compile_fail` qui garde
la déclaration obligatoire pour `IOException`.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`removeAt` :
`! IndexOutOfBoundsException`), `crates/5-stdlib/axle_stdlib/axle/sys/process.axle`
(`argAt` : même déclaration), `crates/2-sema/axle_sema/src/hir_checks/` (la règle
d'ensemble déclaré, E0005).
**Docs** : `.claude/docs/errors/` (E0005) ; `.claude/docs/language/exceptions.md`.
**Ce qui bloque** : une décision de sémantique (distinguer le type d'erreur : les
erreurs de bug ne demandent pas de déclaration). Le premier pas, sans décision, est
la documentation des deux soupapes (§257).
**Taille** : L.
**Sévérité** : moyenne (taxe la plus fréquente du langage ; porte sur des bugs).
**Dépendances** : §257, §15.1 (`!` postfixe).

---

## Concurrence, async et entrées/sorties

Tâches, async, réacteur, flux et pools d'offload : ce qui bloque un porteur, ce qui fuit une place de registre, ce qui manque aux flux.

### §117 — Une lecture ou une écriture de fichier bloquante tient le porteur 🟠

**Ce que le runtime possède se gare.** Canal, `synchronized`, `ReentrantLock`,
`ReadWriteLock`, `Semaphore`, `CountDownLatch`, `Thread.join`, les quatre points
d'entrée bloquants de `std/net`, la résolution de nom synchrone, le `sleep(ms)`
du prélude (un timer du porteur, `wait::sleep_in_task`) et `Process.waitFor`
(`blocking::offload_or`) : une tâche s'inscrit sur la file de la primitive
(`concurrency/wait/`), sur un timer, ou remet son appel système au pool
d'offload, et rend son porteur. Tous sont déclarés `@wait(parks)`, donc un
`async fn` qui les atteint est E0767.

**Ce qui reste est le fichier** : une lecture ou une écriture de fichier
bloquante (`FileInputStream`, `BufferedReader`, les écritures de `std/io`). Dans
le corps d'une tâche elle tient le **porteur** jusqu'à son retour, donc aucune
autre tâche de ce porteur ne progresse, et un programme où la tâche sœur est
celle qui mettrait fin à l'attente se fige. Elle se route comme le réseau —
`blocker::hand_off_blocking` — et reçoit alors `@wait(parks)`. Ce qui retient :
le tampon de l'appelant, qu'une tâche démontée en pleine attente pourrait
libérer sous l'ouvrier ; le réseau paie aujourd'hui une copie pour la même
raison.

`Condition.waitFor` / `waitForMillis` est un trait sans implémenteur : sans file
sous lui, un `signal` se perdrait entre la libération du lock et le parcage ; il
reste refusable tant que la paire lock/condition n'est pas adressable.

**Repro** : deux tâches sur un porteur (`AXLE_CARRIERS=1`), l'une qui lit un
FIFO nommé (ou `stdin`) en mode bloquant, l'autre qui y écrit → la seconde ne
court jamais tant que la première attend. **Garde qui manque** : ce sample,
rouge sans le routage du fichier.

**Deux tâches d'un porteur qui veulent un même socket** n'ont toujours aucun
sample : `test_input_stream_read_into_releases_the_socket_lock_while_parked`
(`crates/5-stdlib/axle_stdlib/native/net/stream.rs`) lit l'ordre sur un fil OS
ordinaire, où `may_run_in_place` répond vrai.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/blocker/handoff.rs`
(`hand_off_blocking`), `crates/4-runtime/axle_runtime/src/concurrency/wait/drive.rs`
(`sleep_in_task`), `crates/5-stdlib/axle_stdlib/native/net/blocking.rs` (`offload_or`),
`crates/5-stdlib/axle_stdlib/native/net/stream.rs` (test de référence sur le socket).
**Docs** : `.claude/docs/concurrency/` (parcage, `@wait(parks)`, offload).
**Repro** : deux tâches sur un porteur (`AXLE_CARRIERS=1`) ; la première lit un FIFO
en mode bloquant, la seconde y écrit : la seconde ne progresse pas.
**Ce qui bloque** : le routage des lectures et écritures de fichier vers
`hand_off_blocking` (avec `@wait(parks)`), et la protection du tampon de l'appelant.
`Condition.waitFor` reste refusable tant que la paire lock/condition n'est pas adressable.
**Garde** : le sample du FIFO décrit ci-dessus, rouge sans le routage du fichier.
**Taille** : M.
**Sévérité** : 🟠.
**Dépendances** : `§89` (flux fichiers asynchrones) ; `§139` (pool d'offload).

### §130 — Un `Thread` qu'on ne joint pas garde sa place de registre pour toujours 🟠

`class Thread` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle:59`)
est la **seule** classe stdlib à place de registre qui ne déclare pas son
`extern "C" fn __release(self) : void;` — les huit autres (mutex, canal,
`StringBuilder`, les flux fichiers…) le posent, et le commentaire qui les
accompagne dit d'où il vient : `drop_insertion` l'appelle à la mort de la
liaison. Sans lui, la place que `axle_thread_spawn` / `axle_thread_create` a
prise dans la table de tâches du fil n'est rendue par personne.

**Ce qui fuit, et ce qui ne fuit pas.** `axle_thread_await` (l'entrée Rust que
`Thread.join` du stdlib appelle) fait bien `map.remove(&handle)` sous le même
emprunt qui décide
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:187`) — un
`Thread` **joint** ne laisse rien. Ce qui fuit est le seul chemin que la doc de
la classe présente comme normal : « dropping the handle detaches the thread »
(`concurrent.axle:56`). Un `Thread` dont la liaison meurt sans `join()` garde son
`TaskEntry::Thread(ThreadHandle<ThreadOutcome>)`
(`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs:74`) — donc le
`ThreadHandle`, et le slot — jusqu'à la fin du processus. Un programme qui
détache en boucle croît sans borne.

**Pourquoi rien n'est devenu rouge**, et c'est le nid du motif :
`tools/watchdogs/check_handle_release_is_compiler_owned.sh` tient exactement
cette règle — « a handle class declares `__release` » — mais il la restreint aux
classes `Closeable`, parce que son argument est celui du `Box` : la place d'une
classe à `close()` *est* l'adresse d'un `Box` Rust, et la rendre deux fois est un
double `free`. `Thread` ne ferme rien et sa place est une clé de table de tâches,
pas un `Box` — le gate a donc raison de l'ignorer, et c'est précisément pour ça
que la fuite est passée. Le mécanisme de `Thread` est le même que celui des huit
autres, la preuve qui le couvre ne l'est pas.

**Ce qui bloque la fermeture, et c'est là que l'entrée vaut.** Écrire `__release`
ne suffit pas : il n'y a **aucun symbole runtime à appeler**. La famille
`axle_thread_*` (`crates/0-base/axle_common/src/abi/symbol.rs:399-403`) porte
`THREAD_SPAWN` et `THREAD_CREATE`, pas d'abandon ; et le `handles::release::<T>`
générique des autres classes fait un `Box::from_raw`, qui sur une clé de table de
tâches est un comportement indéfini et non une libération. La fermeture demande
donc **un symbole de plus** (`THREAD_ABANDON` ou équivalent, la contrepartie de
`axle_thread_await` sans le `join()`) et son test de non-vacuité.

**Décision ouverte, et elle est utilisateur.** Le remède peut aussi être
l'acceptation explicite : la place d'un fil détaché est un fil qui tourne encore,
et le coût est borné par le nombre de fils détachés vivants. Ce qui n'est pas
défendable est l'état actuel — la doc promet le détachement, le code fait une
fuite ; l'un des deux ment.

**Garde qui le tiendrait fermé** : un sample qui détache N `Thread` et lit la
taille de la table de tâches du fil (ou, à défaut de porte de lecture, un
compteur d'entrées vivantes exposé par le runtime) — il doit rester borné. Sans
cette porte, la garde est celle de la classe entière. Les `thread_*.axle` de
`tests/samples/compile_pass/concurrency/` exercent la classe, mais aucun ne
détache sans joindre — la fuite reste donc hors de leur portée.

**Où** : `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` (`class Thread`),
`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs` (`TaskEntry::Thread`),
`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs` (`axle_thread_await`),
`crates/0-base/axle_common/src/abi/symbol.rs` (famille `axle_thread_*`),
`tools/watchdogs/check_handle_release_is_compiler_owned.sh` (gate restreint aux `Closeable`).
**Docs** : `.claude/docs/concurrency/` (threads, détachement) ; `.claude/docs/memory/` (libération des places de registre).
**Repro** : détacher N `Thread` sans `join()` ; la table de tâches du fil garde chaque entrée.
**Ce qui bloque** : aucun symbole runtime d'abandon (`THREAD_ABANDON` ou équivalent)
n'existe ; `handles::release::<T>` fait un `Box::from_raw` qui est indéfini sur une
clé de table. Décision ouverte : symbole d'abandon, ou acceptation explicite et doc.
**Garde** : le sample qui détache N `Thread` et borne la taille de la table, décrit ci-dessus.
**Taille** : M.
**Sévérité** : 🟠.
**Dépendances** : aucune.

### §89 — Des flux fichiers asynchrones (`readAsync` / `writeAsync`) 🟡

`FileInputStream.readAsync` / `FileOutputStream.writeAsync`, rendant un
`Future<…>` résolu par le worker `Offload` sur le modèle de `Socket.readAsync`.
L'architecture est tranchée — l'async vit sur les flux fichiers concrets, jamais
sur `File` — et rien n'est écrit : ni les méthodes `.axle`, ni les shims natifs.
Aucun commit de l'historique ne les contient.

**Ce qui le bloque** : une question à vérifier avant d'écrire le shim, pas un
défaut constaté. Le chemin async réseau ne passe que des scalaires et des
chaînes à ses `extern "C" fn` d'instance ; un flux fichier doit y passer un
buffer `i8[]`, forme que ce chemin n'a jamais exercée. Le premier pas est un
sample qui passe un `i8[]` à un `extern "C" fn` d'instance d'une classe handle
et relit le buffer après la résolution du `Future`.

**Où** : `crates/5-stdlib/axle_stdlib/axle/net/net.axle` (le seul `readAsync` existant,
sur le socket) ; absence de `FileInputStream.readAsync` / `FileOutputStream.writeAsync`
dans `crates/5-stdlib/axle_stdlib/axle/` (vérifié par recherche).
**Docs** : `.claude/docs/stdlib/` (flux fichiers), `.claude/docs/concurrency/` (offload).
**Repro** : aucune méthode async sur les flux fichiers ; `Socket.readAsync` est le modèle.
**Ce qui bloque** : une question à vérifier avant le shim (passage d'un `i8[]` à un
`extern "C" fn` d'instance), pas un défaut constaté.
**Garde** : le sample décrit ci-dessus (`i8[]` passé et relu après résolution du `Future`).
**Taille** : M.
**Sévérité** : 🟡.
**Dépendances** : `§117` (lecture bloquante qui tient le porteur) ; `§139` (pool d'offload).

### §86 — `axle_mutex_destroy` n'a pas de producteur 🟢

La FFI runtime, le variant `HirStmtKind::MutexDestroy` et son lowering codegen
existent ; le côté producteur (reconnaître une liaison dont la durée de vie
possède un slot de mutex) est le crochet ouvert. Aucune surface utilisateur ne
produit de telle liaison aujourd'hui — `synchronized (lock)` opère sur des
globales stables ou des champs — donc le registre runtime ne grossit pas. À
câbler le jour où une API utilisateur `Mutex<T>` arrive.

**Où** : `crates/0-base/axle_common/src/abi/symbol.rs` (symbole), `crates/0-base/axle_hir/src/stmt/mod.rs`
(`HirStmtKind::MutexDestroy`), `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/cleanup.rs` (lowering).
**Docs** : `.claude/docs/concurrency/` (`synchronized`, durée de vie des verrous).
**Repro** : aucune ; aucun producteur de `MutexDestroy` n'existe dans sema.
**Ce qui bloque** : une surface utilisateur `Mutex<T>` qui produise une liaison
possédant un slot de mutex.
**Garde** : un test de sema qui fait produire `MutexDestroy` à la fin de vie d'une
liaison `Mutex`, rouge sans le producteur.
**Taille** : S (le producteur, une fois la surface existante).
**Sévérité** : 🟢.
**Dépendances** : la surface `Mutex<T>` (non décidée).

### §139 — Le pool d'offload plafonne : au-delà, les orthographes bloquantes s'y mettent en file 🟢

**Le chemin fd ne consomme aucun ouvrier** : `acceptAsync` arme le réacteur sur
le descripteur et la tâche se parque. Ce qui prend un ouvrier, c'est une
orthographe **bloquante** — `accept()`, `connect()`, une lecture, une écriture
sans `Async`, une résolution de nom — et il le garde jusqu'à ce que le noyau
rende la main. Le pool grandit d'un ouvrier quand un job n'en trouve aucun libre
(`coro/offload/pool.rs`), et un ouvrier en surplus resté inactif se retire.

**Ce qui reste est le plafond** `OFFLOAD_POOL_MAX` : au-delà de ce nombre
d'appels bloquants que le noyau ne rend pas — autant d'`accept()` sans client —
le job suivant se met en file et n'est servi que lorsqu'un ouvrier se libère, ce
qui peut ne jamais arriver. `dnsResolveAsync` passe par la même file.

**Repro** : `OFFLOAD_POOL_MAX + 1` tâches, chacune sur son `ServerSocket` avec un
`accept()` bloquant et aucun client → la dernière n'est jamais servie.
**Garde qui manquerait** : un compteur d'occupation du pool exposé par le runtime,
lu par un sample après un délai borné — une file qui croît sans se vider plutôt
qu'un timeout indistinguable d'un blocage légitime. Un programme qui sert plus de
pairs bloquants que le plafond doit donner une tâche `…Async` à chaque connexion.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`
(`OFFLOAD_POOL_MAX`, croissance à la ligne d'attribution des ouvriers),
`crates/5-stdlib/axle_stdlib/native/net/blocking.rs` (`offload_or`).
**Docs** : `.claude/docs/concurrency/` (offload, pool des ouvriers).
**Repro** : `OFFLOAD_POOL_MAX + 1` tâches, chacune sur un `accept()` bloquant sans
client : la dernière n'est jamais servie.
**Ce qui bloque** : le plafond est une constante de design ; sa levée ou sa sortie
(ouvrier qui se libère) n'est pas garantie pour un appel bloquant que le noyau ne rend pas.
**Garde** : un compteur d'occupation du pool exposé par le runtime, lu par un sample
après un délai borné.
**Taille** : S (compteur) ; M (si la file doit être bornée autrement).
**Sévérité** : 🟢.
**Dépendances** : `§117` (même routage des appels bloquants).

### 5.13 Les flux socket sont des handles, et n'ont pas besoin de l'être

L'échec est désormais lisible : E0610 refuse la paire « un trait qu'un appel
dispatche + un implémenteur à handle », là où la combinaison sortait de
`module.verify()` en nommant un symbole mangé et ni la classe ni le trait. Le
refus est sur la **paire** et pas sur la déclaration, parce que `: Closeable`
sur `Socket` est légitime et porte le contrôle de fuite E0511.

Ce qui reste, c'est de rendre le refus inutile pour les deux classes qui le
provoquent. `SocketInputStream` / `SocketOutputStream` sont classées handle par
`declares_native_instance_method`, et le raisonnement est circulaire : leur
seule méthode d'instance native est `rawHandle`, qui n'existe **que** parce que
la classe est un handle (« a handle class *is* its `i64`, so a body cannot name
its own receiver »). Leurs `read` / `readBytes` / `skip` sont de l'Axle pur.

Ce qu'il faudrait, mesuré sur le code :

1. `close` est l'autre méthode d'instance native — elle passe en fonction libre
   `streamClose(handle : i64)` + une enveloppe Axle, comme `rawHandle` passe en
   `self.handle`.
2. `Socket.getInputStream` est un shim natif qui **rend** la classe
   (`handles::register(SocketInputStream::from_shared(...))`, un `Arc<TcpStream>`
   cloné) : tant qu'il existe, la classe est possédée par le natif. Il devient
   `fn getInputStream(self) : SocketInputStream { return new SocketInputStream(socketInputHandle(self)); }`
   au-dessus d'une fonction libre qui rend l'`i64`.
3. Les classes deviennent des classes tas ordinaires portant `handle : i64`, et
   peuvent alors déclarer `: InputStream` / `: OutputStream`.

**Le piège à traiter en même temps, sinon c'est une fuite silencieuse** : une
classe à handle est démolie par `stdlib_handle_teardowns` (le `close` natif,
appelé par `drop_insertion` en sortie de portée). Une classe tas ordinaire ne
l'est pas — l'entrée du registre fuit si personne n'appelle `close()`. Il lui
faut un destructeur, ou le mécanisme de teardown étendu aux classes qui portent
un handle en champ.

**Les points 1-3 sont implémentables et l'ont été** (patch validé, `socket_streams`
vert). L'obstacle qui les rendait sans gain — un objet construit dans un blob
stdlib portait une étiquette RTTI que le `switch` de l'utilisateur n'avait
jamais vue, et le programme abandonnait sur `vtable drift` — n'existe plus :
l'étiquette est dérivée du nom qualifié de la classe
(`axle_common::abi::rtti::tag_for_name`), donc elle vaut la même chose dans
toutes les unités. Le point 2 — *« `getInputStream` devient un corps Axle
faisant `new SocketInputStream(...)` »* — abaisse ce `new` dans `stdlib.bc` et
le flux qui en sort est dispatchable côté utilisateur, ce que garde
`tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle`.

**Et le teardown n'a qu'une forme.** Un destructeur écrit
en `net.axle` ne marche pas : `HirClassExport` ne porte pas d'emplacement de
destructeur et `class_method_names` ne filtre que `__ctor`. Donc « étendre le
teardown » et « donner un destructeur » sont le **même** changement : `synth_dtor`
gagne une forme de nettoyage — une méthode d'instance réservée non-levante sur
une classe stdlib portant `handle : i64`, résolue par le même `method_tables` qui
résout déjà `CLOSEABLE_RELEASE_METHOD`, et émise en `HirStmtKind::CloseStdlibHandle`,
que `lower_close_stdlib_handle` abaisse génériquement — **codegen ne bouge pas**.
L'idempotence vient du corps Axle (`if (self.handle != 0) { … self.handle = 0; }`),
donc un `close()` explicite et le teardown composent. Le piège : une telle classe
doit être estampée `Finalization::UserEffecting` et non le `FieldRelease` qu'un
dtor synthétisé reçoit par défaut — un `shutdown()` de socket est observable, et
`FieldRelease` autorise un tier à le sauter.

**Et le garde ne peut pas s'écrire comme l'entrée le supposait** : E0511 refuse
déjà « ouvre et lâche un flux sans `close()` » à la compilation, puisque les deux
classes implémentent `Closeable`. Un échantillon de non-fuite de cette forme doit
contourner E0511 (flux tenu en champ, ou paramètre `own`), ce qui change ce qu'il
prouve.

Ce qui n'est **pas** une piste : rendre les classes à handle dispatchables en
général. Il faudrait leur donner un objet portant `__type_id` — c'est-à-dire
faire, pour toutes, ce que les points 1-3 font pour deux, et perdre le tier
handle qui existe pour qu'une instance stdlib soit un index et pas une
allocation.

- **Où** : `crates/5-stdlib/axle_stdlib/native/net/stream.rs` (`__axle_stdlib_net_SocketInputStream_rawHandle`, `__axle_stdlib_net_SocketInputStream_close` : les deux méthodes natives sont présentes), `crates/5-stdlib/axle_stdlib/axle/net/` (`Socket.getInputStream`), `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle` (cité par l'entrée).
- **Docs** : `.claude/docs/stdlib/net.md` (« class SocketInputStream : Closeable »), `.claude/docs/memory/runtime/destructors.md`.
- **Ce qui bloque** : `close` et `rawHandle` restent natifs dans le code ; le passage en fonction libre (points 1-2) et les classes tas (point 3) ne sont pas dans l'arbre. L'entrée dit « patch validé » : ce patch n'est pas le code présent.
- **Garde** : `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle` ; un sample de non-fuite de flux tenu en champ (contourne E0511).
- **Taille** : M.
- **Dépendances** : `synth_dtor` gagne une forme de nettoyage `CloseStdlibHandle` (`Finalization::UserEffecting`) ; à arbitrer avant le point 3.
- > **À reconfirmer :** l'état « patch validé / socket_streams vert » n'est pas dans la branche ; la reproduction est à refaire sur la branche courante.

### 5.9 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/async-exceptions.md`](../docs/sema/transforms/async-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. `Future<T>` carries `timeout` and `isAlive`
  alone (`expr/dispatch/calls/intrinsics/task_methods.rs`), so the combinator is new
  builtin surface on the async machinery — and a handler that captures
  has to stay live across the `await` the combinator performs, which a
  capturing closure cannot do (E0734, §3.5). The idiom is `try`/`catch`
  around the `await` / `.timeout()`.
- **Où (`Future.catch`)** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/intrinsics/task_methods.rs` (`concurrency_method_call`) ne garde que `timeout` et `isAlive`.
- **Docs** : `.claude/docs/concurrency/` (handles, `Future<T>`), `transforms/async-exceptions.md` (lien dans l'entrée).
- **Ce qui bloque** : un gestionnaire qui capture doit rester vivant à travers l'`await` que fait le combinateur — E0734 (§3.5).
- **Garde** : un `compile_pass` `future.catch(...)` sans capture, un `compile_fail` pour un gestionnaire capturant.
- **Taille** : M.
- **Dépendances** : §3.5 (captures).
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).

### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-backing surface is shipped: `spawn` → `Future<T>` (`await` /
`.isAlive()`), `async fn` → `Future<T>` (same two), `Thread` → `Thread`
(`.join()` / `.isAlive()`), real coroutine
state machines (`hir_passes/concurrency/async_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- **Reactor refinements.** The event loop waits on the OS event queue
  (epoll / kqueue / event ports / IOCP behind `concurrency/coro/io_poller.rs`),
  and the multi-loop substrate is in place (`TaskTable`, `Poller`, `ARMED`
  and `EVENTS` are thread-locals; `spawn` of an `async fn` drives a
  coroutine on the spawned task's own loop). One lever left: a loop can only
  serve the sockets it accepted itself, so an N-core server still needs an
  accept fan-out over `SO_REUSEPORT` or a hand-off channel. (The offload pool's
  ceiling is §139.)
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes).
- **Unbounded awaited-recursion accept loop leaks frames.** The
  documented E0721 workaround (`async fn serve() { await accept();
  ...; await serve(); }`, no base case) never releases a parent's
  frame until its recursive callee resolves — for a real "forever"
  server this is an unbounded frame chain, one per historical
  connection, for the process's lifetime. Needs either a tail-call-style
  frame reuse for self-recursive async fns (mirror of `self_tail_call`
  TRE for the sync world) or an explicit doc caveat against using this
  pattern for a long-running service until measured.
- **No work-stealing across loops.** Each thread owns its `TaskTable` and
  reactor. A stackful task is placed once, before it runs (the injector and
  the deference rule), and a coroutine stays on the loop that minted it; after
  that nothing rebalances: a loop holding the slow connections stays slow while
  a sibling idles. Moving a task that has already run is the second switch the
  carrier model forbids (`carrier_registry::Registry::build`'s doc).
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `async_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
  - **Où** : `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs` (`register_io_eager` : tentative inline unique déjà en place côté runtime), `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/` (le yield à l'état N+1).
  - **Docs** : `.claude/docs/concurrency/io-reactor.md` (« Registration »), `.claude/docs/concurrency/` (async lowering).
  - **Ce qui bloque** : la moitié runtime existe ; reste la garde de réentrée dans l'état machine (« IO déjà Done → continuer sans yield ») qui est une décision sema+codegen.
  - **Garde** : un `compile_pass` d'`await` sur un socket prêt, avec compte des tours de boucle de l'événement.
  - **Taille** : M.
  - **Dépendances** : `async_lowering`.
  - > **À reconfirmer :** le sens exact de « `register_io_eager` ne suffit pas » ; la garde d'état n'a pas été vue dans `async_lowering`.
- **Liveness-minimised frames** — `async_lowering/frame.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (trait ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-consumed handle
  leaks what its backing holds: a coroutine frame, a stackful task's owned
  result (§280), a `Thread`'s table row (§130).
- **Sharpen `may_throw`'s conservative Await taint** — an `await` taints its
  enclosing function with more than the awaited handle can actually raise.
  An exception crossing a handle propagates on its own (the settled row's
  `StashedException`, re-raised at the consume), so the taint is the whole
  residual.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Future<T>`; `lower_async` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

- **Où (15.4, puces restantes)** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/` (`frame.rs` : toutes les locales hissées, « `frame_resident` » non trouvé) ; `crates/4-runtime/axle_runtime/src/concurrency/coro/` (reacteur, `TaskTable`, `Poller`) ; `crates/2-sema/axle_sema/src/hir_checks/` (`may_throw`, E0721 / E0722).
- **Docs** : `.claude/docs/concurrency/` (`io-reactor.md`, handles, `Future<T>`), `.claude/docs/sema/transforms/async-exceptions.md`.
- **Ce qui bloque** : (1) reactor multi-boucle : `SO_REUSEPORT` ou canal de transfert, non construit ; (2) E0721 / E0722 : CFG de suspension, non construit ; (3) récursion async sans cas de base : réutilisation de cadre de type TRE, non construit ; (4) pas de vol de travail : décision d'architecture du transporteur (`carrier_registry`) ; (5) `await` dans les opérandes paresseux : `normalize` ne remonte pas à travers les positions court-circuit ; (6) cadres à vivacité minimale : non construit ; (7) handle jamais consommé : fuite de cadre / résultat / ligne de `Thread` (renvoie §280 et §130) ; (8) `may_throw` sur-approximé par le `await` : résiduel = `StashedException` ; (9) forme de contrat du spawn : `Future<T>` matché au lieu d'un champ.
- **Garde** : un test par puce (`compile_pass` / `compile_fail` E0721, E0722 ; un test de `may_throw`).
- **Taille** : (1) M ; (2) L ; (3) M ; (4) L (décision) ; (5) M ; (6) M ; (7) M ; (8) S ; (9) S.
- **Dépendances** : (7) §280 et §130 ; (2) et (5) §5.9.
- > **À reconfirmer :** (6) « `frame_resident` » n'a pas été trouvé ; l'absence est déduite, pas lue ; (8) la formulation « tout le résiduel » reste à relire.

---

## Bibliothèque standard et migration natif → Axle

Ce que la stdlib n'expose pas encore, ce qui reste natif, et ce qui bloque la migration vers du pur Axle.

### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works, and the
  dynamic-size allocation is shipped: `new T[n]` is a sema-produced
  `HirExprKind` typed `Array { size: Dynamic }` (`crates/0-base/axle_hir/src/expr/mod.rs`).
  Indexing a raw pointer is no longer part of what blocks this — `p[i]` reads
  and writes through `ptr<T>`. What is still missing is producing an
  offset pointer to store or pass: `p + n` is an E0001, and the decision
  behind it is `§70`. Residual : grow + memcpy sur ce tableau dynamique
  (`array_idioms`, test `test_growth_copy_into_a_fresh_array_is_one_checked_copy`).
  - **Où** : `crates/0-base/axle_hir/src/expr/mod.rs`, `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/mod.rs`.
  - **Docs** : `.claude/docs/memory/tiers/dynamic-arrays.md`, `.claude/docs/memory/` (ptr).
  - **Ce qui bloque** : `ptr<T>` n'est pas de première classe (§70).
  - **Garde** : un `compile_pass` de grow via `new T[n]` + copie ; le `compile_fail` de `p + n` (E0001) reste à confirmer.
  - **Taille** : S (réduit au seul grow).
  - **Dépendances** : §70.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
  - **Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs` (`type_param_array`).
  - **Docs** : `.claude/docs/stdlib/collections.md`.
  - **Ce qui bloque** : un champ `T[]` sur paramètre de type est reconnu par `type_param_array` pour les classes-modèles ; la dégradation de `T[N]` reste à reproduire sur un cas utilisateur.
  - **Garde** : un `compile_pass` d'un `class` générique à champ `T[N]`.
  - **Taille** : M.
  > **À reconfirmer :** la dégradation décrite n'est pas reproduite ; `type_param_array` suggère une voie existante.
- **Heap array-local teardown — remaining edges (memory-safe leaks / Phase 2).**
  The nominal case is in place (a heap-backed array local types `HeapOwned<elem>`
  and emits `FreeArray` with the per-slot cleanup, balanced by a `RefcountInc`
  on each `arr[i] = shared` store). Still open:
  - **Huge / header-less `ArrayRepeat` owning-element buffers** keep the
    cleanup-less `DropArray` and leak their elements. `HirStmtKind::DropArray`
    carries `{ ptr, has_header, free_size }` and no per-element disposition; the
    unified tier+header+per-element teardown (add `element_cleanup` to
    `DropArray` and a tier-aware base free over the existing
    `abi::symbol::HUGE_FREE`) is the remaining L effort.
    - **Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/free.rs` (`lower_drop_array`),
      `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/array_free.rs` (`FreeArray` avec `element_cleanup`, déjà en place).
    - **Docs** : `.claude/docs/codegen/lowering/memory/lifecycle.md` (« Three entry points to `emit_buffer_free` »), `.claude/docs/memory/tiers/dynamic-arrays.md`.
    - **Ce qui bloque** : `DropArray` n'a pas de champ `element_cleanup` ; la voie `FreeArray` le porte déjà, donc le travail est d'unifier les deux voies, pas d'inventer le nettoyage.
    - **Garde** : un `compile_pass` avec `ArrayRepeat` d'éléments `Shared` au-delà du seuil de tier huge, vérifiant le décompte de libérations (sample à écrire ; le sample exact n'a pas été vérifié).
    - **Taille** : L.
    - **Dépendances** : aucune ; `HirStmtKind::DropArray` est porté par `axle_hir`, donc un schema bump si la forme est sérialisée (à reconfirmer).
    > **À reconfirmer :** `lower_drop_array` peut déjà traiter un `ArrayRepeat` à éléments possédants via une autre voie ; la fuite annoncée n'a pas été reproduite.
  - **Value-position block tail store** (`{ …; arr[i]=p }`) pops an empty scope
    in `finalize_block_tail` (`walker_ops`) — owning locals in a block-tail
    position are never flushed (pre-existing, any owning local).
    - **Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/block_tail.rs` (`finalize_block_tail`), `.../drop_insertion/walk/walker.rs` (`rewrite_block`).
    - **Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« Value-position blocks »).
    - **Ce qui bloque** : la fermeture du bloc de queue ne remonte pas les locaux possédants (le nom `walker_ops` de l'entrée est périmé : la fonction vit dans `block_tail.rs`).
    - **Garde** : un `compile_pass` `{ …; arr[i] = p }` dont la fuite est visible par le compte de libérations.
    - **Taille** : S à M.
    - **Dépendances** : `drop_insertion`.
    > **À reconfirmer :** la doc de `finalize_block_tail` décrit désormais le vidage de la sortie de fall-through ; le cas `arr[i] = p` en position de valeur n'a pas été rejoué.
  - **`stack`-promoted class with a destructor** (`stack Holder()`) gets no
    `StackDtor`, so its array field + buffer leak (pre-existing).
    > **À reconfirmer :** `drop_insertion/classify.rs` (`stack_alloc_class_with_dtor`) apparie déjà un `StackAlloc` de classe à destructeur avec un `StackDtor` ; le champ tableau de `Holder` n'est pas vérifié (`synth_dtor` le libère-t-il ?). Si le cas est clos, supprimer la puce.
  - **`removeAt` / `set` / overwrite** of a `Shared` slot needs a paired dec on
    the displaced element (Phase 2); the append path is sound.
    - **Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/mem/reclaim_slot.rs` (`lower`, libération d'un slot unique avec `ArrayElementCleanup`), `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`.
    - **Docs** : `.claude/docs/memory/tiers/dynamic-arrays.md` (« Refcount on element assignment »).
    - **Ce qui bloque** : `reclaim_slot` existe ; reste à savoir si `ArrayList.removeAt` / `set` l'invoquent pour le slot déplacé.
    - **Garde** : un `compile_pass` qui écrase un slot `Shared` et vérifie la libération du précédent.
    - **Taille** : M.
    > **À reconfirmer :** la présence de `reclaim_slot` indique un travail partiel ; le chemin `removeAt` n'a pas été lu.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops).
  - **Où** : (a) aucun `class Buffer` dans `crates/5-stdlib/axle_stdlib/axle/` (recherche sans résultat) ; (b) `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/mod.rs`.
  - **Docs** : `.claude/docs/sema/` (bounds elision), `.claude/docs/stdlib/`.
  - **Ce qui bloque** : (a) rien n'a été écrit ; (b) l'élision de bornes sur `T[]` dynamique relève de `relational`/`dataflow`, à reconfirmer.
  - **Garde** : (a) un `compile_pass` d'un `Buffer` borné ; (b) un bench d'induction avec compte de contrôles.
  - **Taille** : (a) M ; (b) M.
  - **Dépendances** : §70 pour (a) si le tampon expose un pointeur ; aucune pour (b).
- **`hashCode(t: T)` generic.** Hashing an arbitrary `T` from pure Axle
  is still impossible: the shipped `@derive(Hashable)` synthesises
  `hashCode()` only for a concrete class whose fields are `i64`-castable
  (`crates/1-frontend/axle_parser/src/declarations/derive/hashable.rs`,
  `derive_hashable`), not for a type parameter.
  - **Où** : `crates/1-frontend/axle_parser/src/declarations/derive/hashable.rs`,
    `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`.
  - **Docs** : `.claude/docs/stdlib/collections.md`.
  - **Ce qui bloque** : le paramètre de type `T` n'a pas de `hashCode` dispatché ; aucun trait `Hashable` bornant `T` n'existe encore pour les collections génériques.
  - **Garde** : un `compile_pass` qui hache une clé générique via `HashMap<T>`, et un `compile_fail` pour `T` non hachable.
  - **Taille** : M.
  - **Dépendances** : §5.11 (bornes de trait sur `T`).

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle` with no `native/` directory — `std/io` is pure Axle over
`std/ffi/libc/fs` plus the `axle_libc_stdin` runtime shim. Async
socket IO (`Socket.connectAsync/readAsync/writeAsync`, `ServerSocket.
acceptAsync`) lives in `native/net/async_io.rs`; there is no async
*file* IO (`readFileAsync` / `writeFileAsync` are not implemented).
Remaining native surface (195 `#[axle_native]` exports across 22 files) and why:

- `native/concurrent/` (locks, channels, atomics, latch, `Async` facade) —
  each shim over a primitive of `axle_runtime::sync`; stays native by
  design.
- `native/net/` (socket, server socket, stream, dns, inet, async socket IO) —
  syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/sys/` (process, subprocess, sys) and its sibling
  `native/system/log.rs` — OS boundary.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (regex, text, uuid) — `json`'s validator migrated to
  pure Axle (`__jsonParse*` recursive descent over byte indexing in
  `axle/text/json.axle`; only `jsonF64ToString` stays native for exact
  IEEE-754 formatting) — proof that a pure-algorithm parser needs
  neither dynamic alloc nor generics, just recursion (already
  supported, `functions/edge_mutual_recursion_even_odd.axle`). `regex`
  is **not** a parallel case and is permanent-native by design (matches
  §15.6's verdict): `native/text/regex.rs` wraps the Rust
  `regex` crate's full Thompson-NFA engine plus its Unicode
  property/case-folding tables — re-implementing that in Axle is not a
  bounded-buffer recursive-descent problem like JSON's validator, it is
  a second production regex engine, and dynamic alloc + generics alone
  would not make Unicode-correct character classes (`\p{L}`, case-fold
  matching) any less of a from-scratch undertaking. `text`'s remaining
  native primitives are Unicode/IEEE boundaries kept on purpose (see
  §3.3's stdlib-native-to-axle-migration recipe); uuid needs the random
  stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

- **Où** : `crates/5-stdlib/axle_stdlib/native/` (`numeric/`, `sys/`, `system/log.rs`, `net/async_io.rs` vérifié présent), `crates/5-stdlib/axle_stdlib/axle/`.
- **Docs** : `.claude/docs/stdlib/` (pages par module), `.claude/docs/stdlib/concurrent.md`.
- **Ce qui bloque** : `numeric/{math,random}`, `sys/*`, `system/log` attendent le couche syscall (§3.4) ; le reste est déclaré permanent natif (§15.6).
- **Garde** : `check_staticlib_set_is_complete.sh` et les `compile_pass` du module migré.
- **Taille** : M par module.
- **Dépendances** : §3.4, §15.6.
- > **À reconfirmer :** `readFileAsync` / `writeFileAsync` : la table « Limits / Uncabled » de `stdlib/concurrent.md` n'a pas été lue entièrement ; l'absence est reprise du texte, non revérifiée.

### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::sys::process.rs`,
`axle_stdlib::native::net::socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

- **Où** : `crates/4-runtime/axle_runtime/src/` (aucun dossier `syscall/` : la recherche ne trouve que `concurrency/sync/platform/unix*.rs` et `concurrency/coro/io.rs`) ; cibles `crates/5-stdlib/axle_stdlib/native/sys/process.rs`, `native/net/socket.rs`.
- **Docs** : `.claude/docs/runtime/` (pages du runtime), `.claude/docs/concurrency/` pour le poller.
- **Ce qui bloque** : rien n'est construit ; le découpage `fs / process / time / net` reste une proposition.
- **Garde** : un test unitaire par shim `syscall::*` renvoyant `Result` ; `check_staticlib_set_is_complete.sh` inchangé.
- **Taille** : M.
- **Dépendances** : préalable de §3.3 (migration des modules `sys/`, `numeric/`).

### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `extern "C" fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is one such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8); the
  `io/*` classes are the others.

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_dtor` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

- **Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs` (`materialise`), `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/field_cleanup.rs` (`owned_field_cleanup`), `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`StringBuilder`).
- **Docs** : `.claude/docs/sema/lowering/stdlib-class-synthesis.md` (« Class shapes »), `.claude/docs/memory/runtime/destructors.md` (« Synthesised destructors »).
- **Ce qui bloque** : (1) une champ brut `i64`/`ptr` n'est pas libéré par `owned_field_cleanup` (qui ne reconnaît que les champs possédant une allocation) ; il faut un `dispose()`/`close()` explicite ; (2) les collections génériques en classe tas régulière ne sont pas câblées (mangling du ctor / méthode pour une instance générique) — à reconfirmer.
- **Garde** : un `compile_pass` de `StringBuilder` (samples `stringbuilder*.axle`) ; un test de champ `i64` non libéré à écrire.
- **Taille** : M.
- **Dépendances** : §3.2 (génériques) pour la partie collections.
- > **À reconfirmer :** la classe `exception-heap` citée dans `stdlib-class-synthesis.md` n'est pas mentionnée dans cette entrée ; le câblage des génériques n'a pas été reproduit.

---

### 11.2 Stdlib modules outstanding

- **IO — shipped, one gap remains.** `trait InputStream` / `OutputStream`
  (`axle/io/io.axle`) + concretes `File` / `FileInputStream` /
  `FileOutputStream` / `ByteArrayInputStream` / `ByteArrayOutputStream` /
  `BufferedReader` / `BufferedWriter` / `PrintWriter` / `Scanner` all ship;
  a `fn drain(s : InputStream)` dispatches polymorphically against any
  concrete stream today (trait dispatch on a *by-value trait parameter*
  works — the outstanding gap is narrower: **`BufferedInputStream` /
  `BufferedOutputStream`** (wrapping *any* `InputStream`/`OutputStream`,
  not just a file) need a trait-typed `own`/`shared` *field*, blocked per
  §83 (un champ typé trait ne porte pas de propriété).
- **Net layer — shipped except the enum.** `class InetAddress`, `HttpClient`
  and its `HttpRequest`/`HttpResponse` builders all ship (`axle/net/http.axle`,
  `axle/net/httpcall.axle`, `axle/net/httpreq.axle`).
  `HttpClient.request(url)` yields an `HttpRequest` whose setters (`header` /
  `query` / `timeoutMillis` / `applying`) chain and whose verbs (`get` / `head`
  / `delete` / `options` / `post` / `put` / `patch` / `postJson` / `putJson` /
  `patchJson`) send it — the verb *is* the method, so there is no
  `enum HttpMethod`-typed builder to modernise. Blocked per §84 (enum
  modernization — native-handle-class declaration-side lowering).
- **Concurrent — partially shipped.** `ReentrantLock` / `Condition` /
  `AtomicI32` / `AtomicI64` / `AtomicBoolean` / `CountDownLatch` ship
  (`axle/concurrent/concurrent.axle`).
  Still missing: `Executors` factory, `AtomicReference<T>` (gated on
  generics + a reference-typed atomic slot).
- **Date / time — `LocalDateTime` shipped, `ZonedDateTime` not started.**
  `LocalDateTime`-equivalent formatting/component/arithmetic functions over
  `i64` millis ship (`axle/time/datetime.axle`, Hinnant's algorithm, no
  chrono dep) — `DayOfWeek` stays deferred (§84, low value vs the 7-branch
  facade boilerplate). `ZonedDateTime` (timezone-aware) not started.
- **`std/json` — no value/type model.** `validate` is pure Axle
  (`axle/text/json.axle` `__jsonParse*` recursive descent over byte indexing;
  only `jsonF64ToString` stays native for exact IEEE-754 formatting), but a
  `JsonValue` tree needs the same dynamic-alloc + generics enablers as §3.2.
- **Modules à venir** (non démarrés) — `std/crypto`, `std/db`. Une référence
  pendante les attend déjà : `axle/text/checksum.axle` renvoie le lecteur vers
  `std/crypto`.
- **`Result<T, E>`** Rust-like — pas urgent (`T | null` et `T ! E` couvrent
  80 %). Voir §15.1 : ce serait un renversement du modèle livré, pas un ajout.

- **Où / état vérifié** (recherche `crates/5-stdlib/`) :
  - `BufferedInputStream` / `BufferedOutputStream` : absents.
  - `Executors`, `AtomicReference` : absents ; `ReentrantLock`, `Condition`, `AtomicI32` présents dans `crates/5-stdlib/axle_stdlib/axle/concurrent/`.
  - `ZonedDateTime` : absent ; `LocalDateTime` présent dans `axle/time/datetime.axle`.
  - `std/json` : `validate` en Axle pur (`axle/text/json.axle`), pas de modèle `JsonValue`.
- **Docs** : `.claude/docs/stdlib/io.md`, `.claude/docs/stdlib/concurrent.md`, `.claude/docs/stdlib/time.md`, `.claude/docs/stdlib/text.md`.
- **Ce qui bloque** : `BufferedInputStream` demande un champ `own`/`shared` typé trait (§83) ; `AtomicReference<T>` attend les génériques (§3.2) et un slot atomique typé référence ; `ZonedDateTime` n'a pas de base de fuseau ; `JsonValue` attend l'allocation dynamique et les génériques (§3.2).
- **Garde** : un `compile_pass` par classe ajoutée ; `Executors` n'a pas de garde avant son design.
- **Taille** : M (`Buffered*`) ; L (`ZonedDateTime`, `JsonValue`) ; S (`Executors` minimal, à designer).
- **Dépendances** : §83, §3.2, §84 (enum HttpMethod).
- **Modules à venir** (`std/crypto`, `std/db`) : non démarrés ; aucune trace dans `crates/5-stdlib/`.
- **`Result<T, E>`** : décision de conception liée à §15.1, pas une entrée de code.

### 20. Entiers non signés — surface stdlib manquante

Le langage est livré (types, opérateurs, casts, E0037/E0038, lanes SIMD,
génériques). Ce qui manque est de la stdlib, de la perf et de la preuve :

- **Formatage / parsing par base** — `axle/text/boxing.axle` livre la famille
  complète (`__formatBinary` / `__formatHex` / `__formatOctal`, `parseI32Base` /
  `parseI64Base`, base 2..=36) mais **signée seulement** : aucune variante non
  signée, et la largeur / le remplissage restent des paramètres privés des
  formateurs, non exposés.
  > **À reconfirmer :** `boxing.axle` porte désormais un rendu par base des non-signés
  > (`__u32ToHex`, `__u32ToBin`, section « u8 / u16 / u32 / u64 — radix rendering ») ;
  > seul le *parsing* par base non signé est confirmé absent (`parseI32Base` / `parseI64Base`).
- **`nuw`** — `IntWrapFlags::NUW`
  (`axle_codegen_kernel/src/builder/flags.rs`) n'a de consommateur que ses
  propres tests ; le seul site de production passe `NSW`
  (`hir_codegen/expr/casts.rs`). Le `nuw` de l'induction de boucle passe par un
  mécanisme parallèle (`InductionNuw` + `LLVMSetNUW`, `loops/range/latch.rs`).
  Brancher le premier demande une variante `NarrowingFit::UnsignedValue` et la
  preuve qui va avec.
- **`relational::width_stamp`** — projette vers `NarrowingFit::SignedValue`
  (`relational/dataflow/width_stamp.rs`), l'unique variante non-`Unknown` de
  `NarrowingFit` (`axle_hir/src/expr/signedness.rs`), et sur une source non
  signée codegen ignore donc le stamp. Un `nsw` perdu sur un aller-retour
  `zext (trunc x)` : gain de perf, pas correction.
- **Divergence de validation des voies SIMD** — `parse_simd_sugar`
  (`axle_parser/src/types.rs`) valide `lanes ∈ {2,4,8,16,32,64}` là où
  `parse_simd_vec_name` (`axle_sema/src/hir_builder/types/names.rs`) valide
  `total_bits ∈ {64,128,256,512}`, donc `i8x2` passe l'une et pas l'autre, et
  `i64x64` l'inverse. Les deux découpent aussi le nom différemment
  (`split_once('x')` contre `rsplit_once('x')`).
- **Où (section 20)** : `crates/2-sema/axle_sema/src/hir_builder/passes/global_const_literals.rs` (`fold_int_literal`, le repli d'un littéral entier), `crates/3-codegen/axle_codegen_kernel/src/builder/flags.rs` (`IntWrapFlags`, `nuw`), `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle` (`i32Max` etc.), `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (formatage signé), `crates/1-frontend/axle_parser/src/types.rs` (`parse_simd_sugar`), `crates/2-sema/axle_sema/src/hir_builder/types/names.rs` (`parse_simd_vec_name`).
- **Docs** : `.claude/docs/stdlib/numeric.md`, `.claude/docs/stdlib/text.md`, `.claude/docs/simd/`.
- **Ce qui bloque** : surface `.axle` des non-signés (parse, format, constantes) ; `const` non signé au niveau fichier (`fold_int_literal`, le repli d'un littéral entier de `global_const_literals.rs`, à relire pour les largeurs non signées) ; `nuw` sans consommateur de production (le seul site passe `NSW`) ; divergence des deux validateurs SIMD.
- **Garde** : le `compile_pass` de constantes non signées aux bornes proposé plus haut ; un `compile_fail` pour `const X : u8 = 256;` ; un test de cohérence des deux validateurs SIMD sur `i8x2` et `i64x64`.
- **Taille** : S (constantes) ; M (formatage non signé) ; S (`nuw`, mais exige `NarrowingFit::UnsignedValue` et sa preuve) ; S (SIMD).
- **Dépendances** : `nuw` dépend de la preuve de `relational`.
- > **À reconfirmer :** la `const SEED : u32` de l'entrée n'a pas été rejouée ; `fold_int_literal` (`global_const_literals.rs`) n'a pas été relu ligne à ligne. `LANGUAGE_REVIEW_03` (audit) dit que le receiver gate admet les quatre largeurs non signées : à vérifier avant toute réduction.

### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link(symbol = …)` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/{math,random}`, `sys/{process,subprocess,sys}`, `system/log` —
each migrates onto the §3.4 syscall layer when reached. Permanent-native
(design decision, not pending): `regex`, the Unicode/IEEE boundaries in
`native/text/{text,json,uuid}.rs`, `concurrent/*`, `net` resolution, RNG
global state, `handles.rs` / `errors.rs`.

- **Où** : `crates/5-stdlib/axle_stdlib/native/` (`numeric/`, `sys/`, `system/log.rs`, `text/regex.rs`, `concurrent/`, `handles.rs`, `errors.rs`).
- **Docs** : `.claude/docs/stdlib/` (pages par module).
- **Ce qui bloque** : rien de nouveau ; cette section est un renvoi vers §3.3 et §3.7, qui portent l'état par module. Le reste est déclaré permanent natif (décision de conception, pas une tâche).
- **Garde** : `check_staticlib_set_is_complete.sh` tant que les archives restent.
- **Taille** : n/a (renvoi).
- **Dépendances** : §3.3, §3.4, §3.7.
- > **À reconfirmer :** l'entrée se réduit probablement à un renvoi ; la décision de la rendre supprimable appartient à l'organisation finale du ledger.

### 298. `@upsert` : cinq rôles publics pour une sonde d'idiome

Une optimisation d'idiome (fusionner `getOrDefault` + `put` en une seule sonde de table)
a exigé que le conteneur **déclare cinq rôles** dans sa surface
(`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` : `insert`, `lookup`,
`probe`, `slot_read`, `slot_write`), et le contrat public porte **trois affirmations « sur
parole de l'auteur »** — « `probe` nomme la case que `lookup` aurait lue », « `lookup` /
`probe` ne mutent rien d'observable », « `slot_write` écrit une case occupée » — que rien
ne vérifie. Le gain est une performance, pas une ergonomie : `m.getOrDefault(k, 0)` +
`m.put(k, c + 1)` s'écrit **exactement pareil** avec ou sans.

Trois issues, par ordre de préférence : reconnaître l'idiome **par forme** (comme
`realloc_idiom` replie `alloc; copy; free; publish` sans annotation) ; réserver
l'annotation au stdlib comme `@wait` (refusé dans un programme par E0011) ; ou la garder
en retirant du contrat public les trois affirmations non vérifiées.

**Repro** :
`tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle` — une classe
**utilisateur** y déclare les cinq rôles.

**Garde** : si la reconnaissance par forme est retenue, un échantillon qui fusionne la
sonde **sans** les annotations et rend le même résultat.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (les cinq
`@upsert("insert" | "lookup" | "probe" | "slot_read" | "slot_write")`),
`crates/2-sema/axle_sema/src/hir_passes/idioms/upsert_idiom/` (le consommateur de
l'annotation), `crates/2-sema/axle_sema/src/hir_passes/idioms/` (le modèle `realloc_idiom`
qui reconnaît par forme).
**Docs** : `.claude/docs/sema/` (la page des idiomes, `upsert_idiom`) ;
`.claude/docs/language/` (annotations de surface).
**Ce qui bloque** : un choix de politique — reconnaître par forme (le modèle est
livré), réserver l'annotation au stdlib comme `@wait` (E0011), ou retirer les trois
affirmations non vérifiées du contrat public.
**Taille** : M.
**Sévérité** : faible (performance, pas de défaut ; surface publique non vérifiée).
**Dépendances** : §232 (moteur d'annotations), §6.2 (sema → HIR).

---

### 299. La nomenclature des modules du stdlib : bégaiement et fourre-tout

Deux défauts de surface de même famille, mais de mécanismes différents.

**Le bégaiement.** Le module est déjà dans le chemin, et chaque nom le répète :
`json::jsonValidate`, `csv::csvField`, `uuid::uuidV4`, `version::versionCompare`,
`url::urlScheme`, `hashString` / `hashI64`. Le `module::` dit déjà d'où vient le nom ;
le répéter **dans** le nom n'ajoute rien et allonge chaque appel.

**Le fourre-tout.** `std::text` porte `regex`, `csv`, `json`, `encoding`, `escape`,
`uuid`, `url`, `version`, `hashing`, `checksum`, `boxing`, `text` — neuf sujets sans
rapport sous un mot qui veut dire « chaîne de caractères ».

Les deux gestes n'ont pas le même coût : renommer le **stem** change les symboles, donc
c'est une **rupture** à faire dans un lot avec des alias ; **déplacer** un module entre
groupes ne casse **aucun** symbole (le mangling est clé sur le stem, pas sur le groupe)
et peut se faire par petits morceaux.

**Repro** : `git grep -n "fn jsonValidate\|fn csvField\|fn uuidV4"` sous
`crates/5-stdlib/axle_stdlib/axle/`. Constat vérifié : `jsonValidate`, `csvField`,
`versionCompare`, `urlScheme`, `hashString`, `hashI64` sont définis sous
`axle/text/`, avec le préfixe répété (`uuidV4` non re-vérifié).

**Garde** : pour le déplacement, un échantillon inchangé qui compile après le
déménagement d'un module ; pour le renommage, le stem ancien et son alias coexistant dans
le même build.

**Où** : `crates/5-stdlib/axle_stdlib/axle/text/` (onze fichiers : `boxing`, `checksum`,
`csv`, `encoding`, `escape`, `hashing`, `json`, `regex`, `text`, `url`, `uuid`, `version`),
`crates/5-stdlib/axle_stdlib/build_modules/` (le stem et le chemin de module),
`crates/5-stdlib/axle_stdlib/tests/common/mod.rs` (le parcours de l'arbre).
**Docs** : `.claude/docs/stdlib/text.md` ; `.claude/docs/stdlib/surface-convention.md`
(la règle méthode / fonction libre) ; `.claude/docs/stdlib/tree.md`.
**Ce qui bloque** : le déplacement ne casse aucun symbole (mangling clé sur le stem) ;
le renommage du stem est une rupture à livrer avec des alias. Décision de nommage
à trancher avant tout geste.
**Taille** : M (déplacement) ; M (renommage avec alias).
**Sévérité** : faible (lisibilité de l'appel).
**Dépendances** : §11.2 (modules stdlib en suspens), §284 (nom de prélude masquant).

---

### 300. `Thread` absent du prélude

Le prélude rend `Future` visible partout (un type du compilateur, minté par `spawn` et par
un `async fn`) mais pas `Thread` : les deux moitiés du même modèle de concurrence suivent
donc deux règles, et chaque fichier qui joint un thread écrit
`use std::concurrent::Thread;`.

**Repro** : `crates/5-stdlib/axle_stdlib/axle/prelude.toml` — `Thread` doit être importé ;
`tests/programs/smalt` le nomme fichier par fichier.

**Le contre-argument est déjà tranché ailleurs** : `sqrt` / `round` / `pow` / `seed` /
`sin` restent hors du prélude **parce qu'un programme est en droit de les définir** — il
ne vaut pas pour `Thread`, dont le nom n'entre en collision avec aucun nom courant. Le
prix d'un nom de prélude masqué par une crate est connu et suivi (§284) : c'est un coût,
pas un blocage.

**Garde** : un `compile_pass` qui écrit `Thread` sans `use`, et la ligne ajoutée à
`prelude.toml`.

**Où** : `crates/5-stdlib/axle_stdlib/axle/prelude.toml` (table des noms auto-importés ;
`Future` y figure en commentaire, `Thread` n'y figure pas), `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` (`class Thread`, ligne 59).
**Docs** : `.claude/docs/stdlib/concurrent.md` ; `.claude/docs/concurrency/` (le modèle
`Thread` et `Future`).
**Ce qui bloque** : rien de technique ; le choix est de surface (une ligne du prélude).
**Taille** : S.
**Sévérité** : faible (ergonomie).
**Dépendances** : §284 (nom de prélude masquant une crate).

---

### §583 — `Path` ne sait pas lister un dossier 🟠

**Constat (ludax, 2026-11-12).** `std::io::path::Path` répond à `exists`, `isFile`, `isDirectory`, `size`,
`mkdirs`, `delete`, mais rien ne donne le *contenu* d'un dossier : ni `Path::list()`, ni itérateur, ni équivalent
dans `std::ffi::libc::fs`. Un programme qui propose un choix de sauvegardes, de niveaux ou de mods ne peut donc
pas être écrit en Axle portable.

**Contournement en place.** smalt a reçu un seam `platform::sys_dir` (un fichier par port) et une façade
`smalt::Folder` (`folders(path)`, `files(path)`, `readable(path)`) :

- Windows : `FindFirstFileW` / `FindNextFileW` / `FindClose` sur `path\*`, `WIN32_FIND_DATAW` lu par décalages
  (attributs à 0, `cFileName` à 44, 592 octets), noms convertis d'UTF-16.
- Linux : `opendir` / `readdir` / `closedir`, `struct dirent` lu par décalages glibc x86_64 (`d_type` à 18,
  `d_name` à 19), repli sur `Path::isDirectory` pour `DT_UNKNOWN` et les liens.

**Ce qu'il faudrait dans la stdlib.** `Path::entries() : ArrayList<string> ! IOException` (noms seuls, sans `.`
ni `..`, ordre trié pour que le résultat ne dépende pas du système de fichiers), ou un itérateur fermable si
l'on veut éviter l'allocation ; et de quoi distinguer dossier et fichier sans un `stat` par entrée (le système
le donne déjà dans l'entrée). Le shim runtime `pathKind` existe : un `pathList` du même genre suffirait.

**Coût du manque.** Deux fichiers `unsafe`-adjacents par port et deux tables de décalages recopiées de l'ABI,
là où une ligne de stdlib suffirait.

## Mémoire et propriété

Les cas où la propriété ou le recyclage d'un champ ne suit pas encore le flot.

### 5.10 Field reclaim still flow-insensitive 🟢

The owned-**local** reassignment reclaim is flow-sensitive (a per-slot
`Unique`/`Aliased` lattice on the kernel engine
`axle_sema_kernel::dataflow::solve_forward` over a HIR→CFG,
`drop_insertion::local_cfg` / `local_flow`). Two follow-ups remain:
- The **field** reclaim (`drop_insertion::field_plan`) is still
  flow-insensitive (whole-program disqualification). A flow-sensitive field
  version could ride the same `solve_forward` + a whole-program CFG.
- The ownership `flow` walker (`hir_checks/ownership/flow/walk/`) settles its
  loops through the kernel's `dataflow::loop_cycle`, but still hand-rolls its
  forward lattice and its branch `meet`. It is the natural second consumer of
  `solve_forward` — migrating it consolidates sema's dataflow on the one
  kernel engine.
- **Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/field_plan.rs` (module `field_plan`, déclaré dans `mod.rs`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/reclaim/local_reclaim.rs` (`eligible_reassigned_locals`) pour le côté local, `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/walk/`.
- **Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« Local reclaim > The floor »).
- **Ce qui bloque** : la reprise flow-sensible des champs demande un CFG de programme entier ; le noyau `axle_sema_kernel::dataflow::solve_forward` existe déjà.
- **Garde** : un `compile_pass` de réaffectation de champ `Shared` suivie d'un rebranchement conditionnel, avec compte de libérations.
- **Taille** : M (champ) ; M (migration du walker `flow`).
- **Dépendances** : aucune hors `solve_forward`.

---

### 507. Un agrégat n'a qu'un propriétaire : pas de copie implicite, `own` pour transférer, `share` pour partager

Aujourd'hui `h.buf = mine;` **déplace** un buffer ou un objet de classe (toute lecture de `mine`
ensuite est `E0501`), `h.name = myString;` **co-possède**, `h.point = myPoint;` **copie**, et
`let b = a;` sur un struct qui contient un tableau **partage le buffer** (`b.buf[0] = 7` écrit
dans `a.buf`, vérifié). Trois contrats pour une même ligne, décidés par `Keep::of_stored_type`
d'après le contenu du type. Le diagnostic de `E0501` dit « consumed by an `own` argument » alors
que le programme n'a aucun argument `own`.

**Décision** : le comportement se lit sur le **genre** du type, jamais sur son contenu. Ajouter un
champ à un struct ne change pas ce que `let b = a;` veut dire.

| Genre (lu dans la déclaration) | `let b = a;`, `h.p = a;`, `return a;` |
|---|---|
| nombre, `bool`, `char`, enum sans payload | copie |
| `string`, `Shared<T>` | co-possession |
| struct, tableau, objet de classe (et, pour la même raison, enum à payload, tuple, `T[N]`) | **aucune copie implicite** : `own a` transfère, ou on reconstruit |

```axle
let b = a;                          // ✗ « un struct ne se copie pas : `own a`, ou construisez-le »
let b = own a;                      // ✓ transfert, `a` est morte (E0501 si relue)
let b = Vec3 { x: a.x, y: a.y, z: a.z };   // ✓ on reconstruit
let b = a.plus(c);                  // ✓ produit frais : rien à marquer
let s = share a;                    // ✓ plusieurs propriétaires : `a` est déplacée dans un Shared
shift(a);                           // ✓ prêté, jamais copié
```

Le mot est `own`, pas un nouveau `move` : `own place` est une **expression** qui cède la
possession de la valeur à `place`, avec le contrat du paramètre `own`.

- **Écrit** là où aucune déclaration n'énonce le transfert et où une source nommée resterait
  lisible : un store, un `let` ou un élément depuis un local, un paramètre non-`own` ou un champ.
- **Non écrit** pour l'argument d'un paramètre `own` (la signature le dit), pour un producteur
  frais (`new`, résultat d'appel), pour un paramètre `own` rangé dans un constructeur, ni pour
  `return`.
- `own` sur un `string` ou un `Shared` transfère sans inc/dec ; il est facultatif.
- `own` sur un scalaire ou un enum sans payload est une erreur : il n'y a rien à transférer.
- Le nœud explicite devient l'**unique source** de la consommation, ce qui supprime la fragilité
  à deux conducteurs (`ctor_inline`).
- Lire un champ agrégat entier dans un `let` (`let p = h.pos;`) et copier un élément
  (`a[i] = a[j]`) sont refusés pour la même raison ; on lit `h.pos.x`, on prête `h.pos` à une
  fonction, ou on reconstruit.
- Un paramètre emprunté ne peut pas être lié ni stocké (`E0513`, comme une classe).

**Ce qui reste ouvert** :
- La règle vaut-elle pour **tous** les agrégats en ligne (struct, enum à payload, tuple, `T[N]`) ?
  Elle est écrite ainsi ; à confirmer pour les trois derniers.
- `unshare` d'un struct qui possède une ressource : `S | null` n'existe pas pour lui (`E0001`),
  sa forme de retour est à décider.
- **Une primitive de copie de tableau** manque dans la stdlib ; la reconstruction d'un struct qui
  contient un tableau en a besoin.
- Le nombre de sites du corpus à migrer n'est pas compté ; la migration est mécanique (le
  compilateur nomme chaque site).
- **La moitié struct est câblée.** `let b = a;` sur un struct qui tient un tableau, un objet ou un
  `Shared<T>` est `E0794` ; `copy a` et `own a` sont les deux gestes
  (`.claude/docs/memory/ownership/aggregates.md`). Reste la même règle pour un tableau et un
  objet de classe, `own` sur un champ, et `share` d'une valeur.

**Repro** : `let a = S { buf: new i32[2], n: 1 }; var b = a; b.buf[0] = 7; return a.buf[0];` →
7 ; un `i32[]` stocké dans un champ puis relu → `E0501` ; un `string` stocké puis relu → compile.
Un struct de scalaires
ou de `string` n'est pas touché.

**Garde** : un `compile_fail` qui fixe le message de la forme sans `own` (avec le hint `own x`),
pour un struct, un tableau et un objet ; un `compile_pass` par forme où `own` est écrit, facultatif
ou interdit ; un test qui ajoute un champ à un struct et vérifie que le verdict d'un `let b = a`
ne change pas.

**Où** : `crates/2-sema/axle_hir_facts/src/ownership/param/keep.rs` (`Keep::of_stored_type`, à lire
sur le genre), `crates/2-sema/axle_sema/src/hir_checks/ownership/` (`apply_store_consume`),
`crates/1-frontend/axle_parser/src/expressions/` (le préfixe `own`),
`.claude/docs/memory/ownership/transitions.md`, `docs/src/language/tour.md` (« Structs — value
semantics »).
**Taille** : L. **Sévérité** : 🟠. **Dépendances** : §484, §474, §515.

---

### 508. Trois optimisations dépendent du programme entier, donc changent sans que la ligne change

- **Atomicité par classe** : l'analyse de localité de thread part des `spawn` / `Thread::run`
  et des signatures `extern` ; un `spawn` ajouté ailleurs rend atomiques les refcounts de
  toute la classe qu'il atteint. Pas de moyen d'écrire « ce handle est local » avec une
  vérification.
- **`Borrows` / `Consumes`** : un paramètre `Shared<T>` n'est `Borrows` que si chaque site
  d'appel observé passe une place stable ; ajouter un appel peut changer les inc/dec émis.
  Un paramètre sans site d'appel observé reste `Consumes`.
- **`refcount_pair_is_net_zero`** : la paire inc/dec d'un alias disparaît quand il est lu
  exactement une fois ; une lecture de plus la rétablit.

Aucune n'est une faute de correction : c'est du déterminisme de performance — un benchmark
bouge, et la régression est impossible à bisecter à la ligne.

**Décision** : couper la convention du paramètre `Shared` en deux faits **locaux**.

- Côté appelé, « ne retient pas » (c'est déjà `captured_params`).
- Côté site d'appel, « argument stable pendant l'appel » : un local, un paramètre ou `self`
  à travers des projections ; une lecture de champ ou un résultat d'appel ne l'est pas.
- `Borrows` cesse alors de dépendre des autres sites d'appel, et une lecture seule d'une
  place stable ne coûte **aucune** opération de refcount.
- Pour un argument instable, c'est l'**appelant** qui tient une référence pendant l'appel.
- Un alias seulement lu tant que sa source reste vivante est une liaison empruntée, quel que
  soit le nombre de lectures.
- L'atomicité reste par classe, mais chaque décision enregistre sa cause : le journal des
  décisions nomme la cause (lancement, signature `extern`, arête `Owner.field`), et la
  convention de paramètre ainsi que la paire d'un alias y déposent leurs refus.

**Ce qui reste ouvert** : les appels à travers un trait ou une valeur de fonction exigent une
convention unique pour toutes les surcharges (commencer par les appels directs) ; les
méthodes et les constructeurs deviennent éligibles une fois le fait de site posé.

**Repro** : un `Shared` local sans `spawn` → 0 `atomicrmw` dans l'IR ; le même avec un
`spawn` qui le touche → 4 `atomicrmw` et 3 fences (`--emit=llvm`).

**Garde** : un test IR qui fixe le nombre d'opérations de refcount émises pour un alias, avant
et après l'ajout d'une lecture ; un `compile_pass` `ALLOC_BALANCED` par forme d'argument
(place stable, champ, résultat d'appel, allocation fraîche).

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/` (`thread_locality`),
`crates/2-sema/axle_sema/src/hir_passes/memory/` (`param_rc_convention`, `refcount_balance`),
`.claude/docs/memory/tiers/shared-refcount.md`.
**Taille** : M. **Sévérité** : 🟡. **Dépendances** : §487.

---

### 509. Un getter qui renvoie un champ possédé fuit l'objet entier, sans diagnostic

`fn data(self) : i32[] { return self.buf; }` est admis. Quand le résultat sort de la portée
qui possède l'objet, le programme est gardé sûr en **retenant le destructeur du propriétaire**,
donc l'objet fuit. C'est le bon côté de la prudence, dans un idiome quotidien, et rien ne le
signale. La doctrine du dépôt (« une erreur, pas une fuite ») penche pour refuser.

**Décision** :

- Le getter reste **légal** : c'est une **vue** liée au receveur.
- Quand la vue survit à son propriétaire (`return h.data();` depuis une fonction qui possède
  `h`), c'est une **erreur avec un hint** — aujourd'hui l'objet fuit en silence. Pas de copie
  automatique.
- Sortir un champ d'un objet s'écrit `own self.field`, et le champ doit être `T | null` : le
  destructeur est ainsi **forcé par le type** de traiter le null.
- Un champ non nullable combiné à un `drop()` utilisateur est refusé : `E0788` refuse déjà la
  méthode `own self` qui renvoie un tel champ.
- Une classe sans `drop()` utilisateur consommée par `own self` peut renvoyer un champ.

**Ce qui reste ouvert** :

- Il manque une primitive stdlib de copie de tableau (le hint en a besoin).
- Vérifier que le destructeur synthétisé est null-safe pour un champ `T[] | null`.
- Le rétrécissement de null d'un champ n'est pas suivi : `drop()` lit à travers un local.
- Le refus ne couvre que la méthode `own self` qui renvoie un champ : l'erreur sur la vue qui
  survit à son propriétaire (`return h.data();`) reste à écrire.

**Repro** : `h.data()` renvoyé d'une fonction qui possède `h` → compile et s'exécute.

**Garde** : un `compile_fail` sur la forme refusée ; un `ALLOC_BALANCED` sur la forme qui
copie.

**Où** : `.claude/docs/memory/philosophy.md` (la fuite documentée comme conception),
`crates/2-sema/axle_sema/src/hir_checks/ownership/`.
**Taille** : M. **Sévérité** : 🟠. **Dépendances** : aucune.

---

### 510. Le contrôle bas niveau s'arrête à `extern "C"`

Cinq manques, chacun vérifié sur le binaire :

- **`@align(N)`** n'existe pas (`E0011`) ; les allocations et les tableaux sont alignés 16
  au plus, et une lane SIMD qui veut 32 est placée quand même.
- **`@layout(packed)` hors d'un `extern "<abi>"`** est refusé (`E0751`) : un buffer binaire
  (fichier, protocole) passe par un `extern "C" struct`.
- **`sizeof<T>()` / `offsetof`** exigent un layout promis (`E0752`).
- **Bornes et dépassements** : pas d'accès non vérifié et visible (`xs[i]!` ne parse pas), pas
  de `checkedAdd` / `wrappingAdd` (`E0015`) ; les entiers wrappent toujours.
- **Pas d'`asm!`, de volatile, de barrière** exposés.

L'auteur a posé ce lot **hors périmètre** de la vague de surface de novembre ; il reste à
décider si Axle veut écrire son propre runtime (auquel cas `asm!` et volatile servent), et la
porte d'un accès non vérifié doit être aussi visible qu'`unsafe`.

**Repro** : `@align(32) struct V { x : i32; }` → `E0011` ; `n.checkedAdd(1)` → `E0015`.

**Garde** : un `compile_pass` par forme retenue.

**Où** : `crates/2-sema/axle_sema/src/` (annotations de layout), `.claude/docs/memory/tiers/overview.md`.
**Taille** : S à L selon le manque. **Sévérité** : 🟡.

---

### 511. La concurrence expose deux points d'entrée pour un thread, et un `join` qui jette sur le chemin heureux

- `Thread::run(f)` démarre un thread ; `Thread::create(f)` puis `t.run()` aussi : deux
  façons, dont le `run` d'instance se confond avec le `run` statique.
- `Thread::run` et `t.join()` déclarent `! IllegalStateException` : le chemin heureux d'un
  handle valide oblige l'appelant à déclarer l'exception (`E0005` sinon).
- `t.timeout(ms)` attend et rend la valeur ; `await t.timeout(ms)` est `E0728`, et le nom
  suggère un handle attendable.
- Pas de type qui **possède** la donnée qu'un verrou protège : `synchronized (x)` verrouille
  une identité d'objet, et un `Shared` muté sans verrou compile.

L'auteur a posé ces points hors périmètre de la vague de surface de novembre ; ils restent à
décider un à un.

**Repro** : `let t : Thread = Thread::create(w); t.run(); t.join();` dans un `main` sans `!` → `E0005`.

**Garde** : un `compile_pass` par forme retenue, un `compile_fail` par forme refusée.

**Où** : `crates/5-stdlib/axle_stdlib/axle/concurrent/`.
**Taille** : S à M. **Sévérité** : 🟢. **Dépendances** : §300.

---

### 512. La même intention a plusieurs formes d'appel dans la stdlib

| Intention | Formes aujourd'hui |
|---|---|
| écrire | `print` / `println`, `Console::print` / `println`, `PrintWriter.print` |
| longueur | `s.length` (propriété), `xs.size()` (méthode) |
| valeur par défaut d'une lecture | `m.get(k) ?? 0` et `m.getOrDefault(k, 0)` |
| résultat d'une mutation | `add` → `bool` (toujours vrai), `set` → `bool`, `put` → `void`, `pop` → nullable, `removeAt` → exception |
| texte | `@derive(ToString)` + `.toString()`, `${x}`, `println(x)` |
| itérer une `string` | impossible (`E0517`) ; `char` UTF‑32, `string` UTF‑8, `length` en points de code |

La règle qui manque s'énonce : un nom qui lit un état stocké est une propriété, un nom qui
calcule ou peut échouer est une méthode, un nom sans receiver est une fonction libre du
module. Les quatre canaux d'un même hors-bornes sont déjà suivis par `§472` (I-17).

**Repro** : `xs.add(1)` renvoie un `bool` que personne ne peut tester faux ; `let n = s.length;`
et `let m = xs.size();` dans le même programme.

**Garde** : un test stdlib qui refuse qu'une même condition d'erreur traverse deux canaux.

**Où** : `crates/5-stdlib/axle_stdlib/axle/`, `.claude/docs/stdlib/surface-convention.md`,
`docs/src/language/conventions.md`.
**Taille** : M (breaking sur la stdlib). **Sévérité** : 🟢. **Dépendances** : §472.

---

### 513. `type X = Y` crée un type distinct, pas un alias

`type UserId = i64; let u : UserId = 4;` est `E0001` (le littéral est `i32`, `UserId` est un
`TypeId` propre, enveloppant un champ) ; `let n : i64 = u;` aussi. Le mot et la doc disent
« alias » ; le compilateur construit un type nominal.

**Proposition** : nommer les deux notions — `type X = Y` alias transparent sans `TypeId`, et
un mot distinct pour le type nominal (`newtype`).

**Repro** : les deux lignes ci-dessus → `E0001`.

**Garde** : un `compile_pass` pour l'alias transparent, un pour le type nominal.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/`, `.claude/docs/language/types.md`.
**Taille** : S. **Sévérité** : 🟡 (breaking).

---

### 582. `==` compare le contenu : il reste les nombres mixtes exacts, les tuples et `T[N]` 🟡

Décision de langage : `==` est l'égalité de **contenu**, `===` l'**identité**. Livré : `===` /
`!==` (identité, E0772 sur une valeur), `@derive(Eq, Hashable)` sur struct et enum, `==` sur un
struct / enum à données / classe par son `equals` (E0761 sans `equals`, indice `@derive(Eq)` /
`===`).

**Ce qui reste.**

- **Nombres mixtes exacts** : `i32 == u32` (refusé aujourd'hui, E0001), `i64 == f64` exact
  (`9007199254740993 == 9007199254740992.0` vaut vrai : l'entier est arrondi en `f64`), un signé
  négatif jamais égal à un non signé, `NaN` égal à rien. Demande une marque de la forme
  d'égalité sur `HirCmpBinary` (champ sérialisé : bump de `CURRENT_SCHEMA_VERSION`) et une porte
  `axle_codegen_kernel` (test de plage + aller-retour de conversion).
- **Tuples et `T[N]` d'éléments Eq** : refusés (E0761) ; ils n'ont pas de méthode `equals` à
  appeler, l'égalité élément par élément reste à écrire.
- **`T | null`** : `==` entre deux `T | null` compare l'adresse tant que `T` est une classe, et
  refuse un struct ; la comparaison des charges utiles quand les deux sont présentes reste à faire.
- **Marque d'identité** : `===` marque son nœud par un type commun `Ptr(None)`, faute d'un champ
  dédié ; un `User(id)` pas encore enregistré n'est pas refusé par `===`.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/binary/` (`cmp.rs`, `structural.rs`),
`crates/2-sema/axle_sema/src/hir_checks/types/aggregate_equality.rs`,
`crates/3-codegen/axle_codegen/src/hir_codegen/ops/cmp.rs`.

**Garde** : un `compile_pass` par cas à exit code distinct, un `compile_fail` par refus.

**Taille** : M.

### §611 — `copy` ne duplique ni une valeur de fonction, ni un `Weak<T>`, ni un struct nullable 🟢

`copy a` copie champ par champ (`value_gestures::copy_shape`) : les octets pour une donnée simple,
un clone pour un `string`, un tampon neuf pour un `T[]` de nombres, de `Shared<T>` ou de `string`,
le handle pour un `Shared<T>`, le `clone()` de sa classe pour un objet, une marche élément par
élément pour un tableau de structs ou d'objets, et un test de nullité pour un `T | null` sur une
chaîne, un tableau ou un objet. Tout autre champ est refusé (`E0796`), et le struct ne se transmet
alors que par `own`.

```axle
struct Watch { pub target : Weak<Node>; pub n : i32; }
let g = copy h;      // E0796 : `target` est un `Weak<Node>`, qui n'a pas de copie
```

**Ce qui bloque.**

- Une valeur de fonction : son environnement capturé a un propriétaire que la copie ne peut pas
  reproduire sans décider qui le libère.
- Un `Weak<T>` : la copie devrait prendre un compte faible, et le HIR n'a pas de `WeakInc`.
- Un struct nullable (`S | null` où `S` tient un stockage) : sa forme taguée n'a aucun teardown,
  donc ni la copie ni l'original ne libéreraient ce que la valeur tient.
- Un tableau de tableaux : la marche par élément ne s'applique pas à un élément qui est lui-même
  une marche.
- Un `string[]` est copié en tampon neuf qui nomme les mêmes chaînes, parce qu'un `string[]` ne
  possède pas ses chaînes. Le jour où ses slots les possèdent (§539), cette forme doit cloner.

**Garde** : `compile_fail/structs/copy_of_a_struct_holding_an_object.axle` tient le refus d'une
classe sans `clone()` ; un `compile_pass` équilibré par forme levée.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/mem/value_gestures/copy_shape.rs`.
**Docs** : `.claude/docs/sema/lowering/value-gestures.md`. **Taille** : S par forme.
**Dépendances** : §539.

## Projet, CLI, modules et point d'entrée

L'outillage de projet qui touche le langage : workspaces, découverte de modules, annotations, entrée du programme, orthographe CLI.

### §127 — L'entrée du programme : la conception est arrêtée, rien n'est construit 🟠

**Ce que S5 a reporté, et qui reste entier.** Le plan à tâches à pile fait de
`spawn` une pile et non un `pthread_create` (S2, livré) ; il lui manque la
pièce qui n'a de sens qu'au premier second fil OS, et cette entrée est la
sienne :

- **`axle_runtime_main`** — « l'entrée devient une tâche sur le fil du
  programme ». Aujourd'hui `main` s'exécute comme `main` : c'est le fil du
  programme, et il *est* le porteur parce qu'une frame non-tâche conduit en
  place (`concurrency/blocker/handoff.rs`, `may_run_in_place`).

**La conception a été arbitrée, et l'arbitrage est le contenu utile de cette
entrée.** Deux formes étaient en lice : **A**, le runtime définit l'entrée et
appelle le programme ; **B**, pas de symbole neuf — des porteurs créés
paresseusement, le fil du programme restant le porteur 0. **A tient, et B est
plus coûteuse qu'elle n'en a l'air.** La raison décisive n'est pas la taille,
c'est que **B réintroduit un symbole d'entrée de toute façon** : l'ABI d'une
tâche est `extern "C" fn(*mut u8) -> i64` tandis que `main` est `i32(void)` ;
poser `main` sur un porteur demande donc cette entrée sous un second symbole
adressable — exactement le renommage qu'A paie déjà.

**À rouvrir avant de construire A** : le pool de porteurs livré est la forme
**B** sans son coût — `carrier_registry::boot` démarre les porteurs
paresseusement au premier `spawn`, le fil qui boote devient le porteur 0, et
`main` reste une trame non-tâche qui conduit la boucle en place
(`concurrency/carrier/mod.rs`, « which is what leaves `main` a carrier without
the runtime taking the entry point over »). L'argument de l'arbitrage qui
citait un invariant de `blocker/mod.rs` (« une tâche reste sur le porteur qui
l'a mintée ») ne tient plus : une tâche migre une fois, avant d'avoir tourné,
vers un pair. Ce qu'A apporterait encore — `main` parquable comme une tâche —
est à justifier par un besoin mesuré, faute de quoi l'entrée se supprime.

**Le renommage n'est pas huit éditions mécaniques, et c'est ce qui trompe.**
`fn_name::MAIN` porte **deux rôles confondus**, et le change les sépare :

| Rôle | Site | Ce qu'il devient |
|---|---|---|
| Le **nom du symbole émis** | `hir_codegen/functions/declare.rs:86` — `let llvm_name = f.linked_symbol();` | `axle_runtime_main`, par le mécanisme `link_name` **qui existe déjà** (lu via `linked_symbol()`) |
| L'**identité** « c'est l'entrée du programme » | `HirFunction::is_program_entry()`, lu par `emit_body.rs:134,161`, `return_policy.rs:26,64`, `declare.rs:65` | inchangé : il teste `f.name`, que le renommage ne touche pas |

C'est ce qui rend A abordable : `declare.rs:86` retombe déjà sur `f.name`, donc
poser un `link_name` sur la fonction d'entrée renomme le symbole **sans qu'un
seul lecteur d'`is_program_entry()` bouge**. Les huit sites qui lisent le
littéral `"main"` ailleurs (`profile_map.rs`, `profile_dump.rs`,
`commands/profile.rs`, `axle_cli/tests/integration/emit.rs`, …) suivent ce
qu'ils cherchent — le symbole, ou l'identité — et aucun ne décide du layout.

**Le site douloureux, et c'est lui qui fixe le prix.** `post_link.rs:57`
(`if f.name() == fn_name::MAIN { continue; }`) garde `main` `External` **par
nom**, pendant que `link_visible_symbols` (`post_link.rs:192`) n'admet que les
`c_export`, les définitions possédées par l'unité et l'état partagé.
Le symbole d'entrée n'est aucun des trois : internalisé, il est supprimé par
`globaldce`, et `libaxle_runtime.a` — **une autre unité de traduction**, la
couche Rust n'est pas repliée en bitcode (`axle_runtime/README.md:8`) — ne
trouve plus rien contre quoi résoudre son appel. Il faut donc une quatrième
catégorie dans `link_visible_symbols`, et le commentaire de `post_link.rs:54`
se réécrit dans le même commit (CONV-035 : un commentaire qui contredit le code
est un bug de l'un des deux).

**Réserve à lever avant d'écrire la première ligne** : `libaxle_runtime.a` est
liée à chaque binaire, mais le binaire d'un **consommateur C** de la stdlib
(le cas `c_export`) attend un `main` de la plateforme. Une entrée définie par le
runtime doit donc rester compatible avec ce chemin, ou le chemin doit être
déclaré hors périmètre dans le même commit.

**Sortie prévue** : S8 ne la supprime pas — elle survit à la mort d'`async fn`.
Cette entrée se **supprime** quand `axle_runtime_main` est posé, pas avant.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs`
(`f.linked_symbol()`), `crates/3-codegen/axle_codegen/src/post_link.rs`
(`internalize_post_link`, `link_visible_symbols`),
`crates/0-base/axle_hir/src/program/model/function.rs` (`is_program_entry`),
`crates/0-base/axle_common/src/abi/fn_name.rs` (`MAIN`),
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs` (boot),
`crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` (la phrase
« leaves `main` a carrier »), `crates/4-runtime/axle_runtime/src/concurrency/blocker/handoff.rs`
(`may_run_in_place`).
**Docs** : `.claude/docs/runtime/modules/concurrency.md` (section *Boot*).
**Repro** : aucun — conception, pas de comportement à reproduire. `axle_runtime_main`
n'existe dans aucun fichier du dépôt (vérifié).
**Ce qui bloque** : deux décisions ouvertes — (1) prouver qu'un `main` parquable
est nécessaire (sinon la forme B livrée suffit et l'entrée se supprime) ; (2)
la compatibilité avec le consommateur C de la stdlib (`c_export`), qui attend un
`main` de la plateforme.
**Garde** : aucune. Le garde sera un test d'intégration qui lance un programme
dont `main` est parqué (« `main` parquable ») ; à écrire avec la construction.
**Taille** : M.
**Sévérité** : faible (pas de défaut observable aujourd'hui ; dette de conception).
**Dépendances** : §5.9 (async), §15.4 (reactor).

### 254. Aucune découverte automatique des modules 🟢

Un crate doit **lister chacun de ses modules** pour qu'ils soient compilés. Le
corpus réel le fait à la main, et l'oubli d'une ligne est une erreur silencieuse :
le fichier existe, n'est pas compilé, et rien ne le dit. Aucune page ne promet
l'inverse, mais rien n'avertit non plus.

**Pour le fermer** : tout `.axle` sous `src/` — et sous les répertoires du port
actif — fait partie du crate ; le fichier racine ne déclare plus que les
réexports. Le système de ports sait déjà **quelle** racine est active
(`axle.toml`), donc le reste est une énumération de répertoire.

**Garde** : un projet à trois modules dont le fichier racine n'en nomme aucun
compile et atteint le troisième ; plus le cas refusé (deux fichiers du même
répertoire déclarant le même nom de module).

**Où** : `crates/6-tools/axle_project/src/graph.rs` (le graphe d'imports, qui suit
les `use`), `crates/6-tools/axle_project/src/use_paths.rs`,
`crates/6-tools/axle_project/src/model.rs` (`file_set`, `discover`),
`crates/6-tools/axle_project/src/manifest.rs`.
**Docs** : `.claude/docs/lsp/project-model.md` (*Discovery at a glance*, le
graphe `use` → fichier).
**Repro** : un dossier `src/` avec trois `.axle` dont la racine n'importe qu'un
seul module : le CLI ne compile que le module atteint par `use` ; les deux autres
ne sont pas compilés.
> **À reconfirmer :** le mécanisme actuel est un parcours depuis l'entrée par
> `use` (pas de mot-clé `mod`, aucune liste dans `axle.toml` relue). L'énoncé
> « un crate doit lister chacun de ses modules » est donc à reformuler avant de
> dimensionner l'entrée : le problème réel est la **non-compilation silencieuse**
> d'un fichier non importé, pas une liste à tenir à la main.
**Ce qui bloque** : une décision de surface — faut-il que tout `.axle` sous
`src/` appartienne au crate (et donc soit compilé et vérifié), ou que le graphe
`use` reste la seule voie. Le port actif est déjà connu (`axle.toml`).
**Taille** : M.
**Sévérité** : faible (un fichier non importé n'est pas compilé ; le signal manque).
**Dépendances** : §19 (multi-crate), §79 (visibilité de répertoire et de port).

### §861 — Deux modules d'un même crate ne peuvent pas déclarer le même nom de type 🟢

Les noms de premier niveau d'un crate forment un seul espace, quel que soit le module : le chemin
`crate::a::shape` ne sépare rien.

```
src/a/shape.axle   pub trait Shape { fn v(self) : i32; }
src/b/shape.axle   pub trait Shape { fn v(self) : i32; }
src/main.axle      use crate::a::shape::…;  use crate::b::shape::…;
```

**Repro** : `axle build` sur ce projet → `E0003 Duplicate declaration: Shape` sur `src/b/shape.axle:1`.
Entre deux **crates**, le même nom est accepté et les deux traits restent distincts (un objet du `Shape`
de l'un est refusé là où celui de l'autre est attendu).

**Ce qui est à trancher** : un espace de noms par module (le chemin `use` qualifie déjà le symbole), ou
un espace par crate assumé — et dans ce cas écrit dans `docs/src/language/` et dans le message de
E0003, qui ne dit pas que l'autre déclaration vit dans un autre module.
**Où** : `crates/2-sema/axle_sema/src/hir_builder/tables/names.rs` (`types_by_name` par crate,
`lookup_type`), `crates/2-sema/axle_sema/src/error/msg/name.rs` (`duplicate_declaration`).
**Docs** : `docs/src/getting-started/projects.md`.
**Garde** : un `compile_pass` multi-module avec deux types homonymes si l'espace devient par module ; un
`compile_fail` E0003 nommant les deux modules sinon.
**Taille** : M (par module) / S (assumé).
**Sévérité** : 🟢.
**Dépendances** : §254 (découverte des modules).

### 19. Multi-crate / workspaces — follow-ups

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types.
  The gap starts at the parser, not at sema — type position accepts a bare
  identifier and `AxleType::Named` carries a single `name: String` with no path
  segments (`axle_parser/src/types.rs`), so `resolve_named`
  (`hir_builder/types/resolve_ctx.rs`) is never handed a path to resolve.
  Wiring it means a path-shaped type in the AST first, then
  `ctx.resolve_crate_item` when the root is a dep alias.
- **Unknown crate alias — pas de diagnostic dédié** : un `use foo::x` dont la
  racine est inconnue retombe sur le chemin d'import opaque, et un `foo::x()`
  qualifié sur callee-not-callable. Le code `E0026` a depuis été repris par la
  conformité de trait (`class_missing_trait_method`), donc réintroduire ce
  diagnostic demande un code neuf.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.

> Ownership note : les trous de résolution — type cross-crate qualifié sans
> `use`, l'alias de crate inconnu, les alias `use` de stdlib globaux au
> workspace — sont du travail **sema** (`axle_sema::types::resolve_named` / la
> séparation `base`/`local` de l'`IdTable`), pas `axle_project`. Le seul item
> côté `axle_project` est le lourd : les sources `git`/registry de `Dependency`
> (un fetcher + un résolveur SemVer, pas un patch borné).

- **Où** : `crates/6-tools/axle_project/src/manifest.rs` (`enum Dependency`, path seul) ; `crates/2-sema/axle_sema/src/hir_builder/passes/xcrate.rs` (`register_xcrate_use`) ; `crates/2-sema/axle_sema/src/hir_builder/ctx/crate_ctx.rs` (alias de dépendance) ; `crates/6-tools/axle_project/` pour le modèle LSP (`unit` / `model::build_unit`).
- **Docs** : `docs/src/toolchain/manifest.md` (`[dependencies]`), `.claude/docs/lsp/` (projet multi-fichiers), `.claude/docs/overview/`.
- **Ce qui bloque** : (1) LSP cross-crate : `keep_cross_crate=false` dans `build_unit` ; il faut le graphe de workspace et `ExportTable` ; (2) type qualifié `dep::Type` : `AxleType::Named` ne porte qu'un `name: String` (`axle_parser/src/types.rs`), donc `resolve_named` ne reçoit jamais de chemin ; (3) alias de crate inconnu : pas de diagnostic dédié, code à minter (`E0026` repris) ; (4) alias `use std::…` globaux au workspace ; (5) sources git/registre : fetcher + résolveur SemVer.
- **Garde** : (1) test LSP hover/complétion franchissant une frontière de crate ; (2) `compile_pass` d'un `dep::Type` en position de type ; (3) `compile_fail` sur `use foo::x;` avec `foo` inconnu ; (4) fixture à deux crates aux alias différents.
- **Taille** : (1) M ; (2) M ; (3) S ; (4) S ; (5) L.
- **Dépendances** : (2) dépend d'un chemin de type dans l'AST ; (5) n'est pas borné.
- > **À reconfirmer :** l'entrée « type qualifié sans `use` » est décrite comme ouverte ; l'état actuel de `AxleType` n'a pas été relu. Les points (2)-(4) relèvent de sema (voir la note d'appartenance ci-dessus), (1) et (5) de `axle_project`.

---

### 24 Aucune orthographe CLI pour éteindre une feature

`axle build --features <noms>` allume une feature du crate racine, et une
arête `[dependencies]` en demande à sa dépendance — deux ensembles qui
s'unissent quand deux dépendants divergent
([`workspace::builder`](../../crates/6-tools/axle_project/src/workspace/builder.rs),
gardes `test_root_features_flag_does_not_reach_a_dependency` et
`test_dependency_edge_enables_a_feature_and_two_edges_union`).

Le mécanisme sait déjà éteindre : `fold_features(declared, requested)`
lit `requested` avant le défaut déclaré, donc un `false` demandé gagne.
Rien côté CLI ne sait l'écrire — pas de `--no-default-features`, pas de
syntaxe de retrait dans `--features`. Une feature déclarée `true` par
défaut ne peut donc être coupée qu'en éditant le manifeste.

C'est étroit tant qu'aucune feature du corpus ne démarre allumée ; ça
cesse de l'être au premier backend qu'une bibliothèque veut activer par
défaut.

- **Où** : `crates/6-tools/axle_project/src/ports/table.rs` (`fold_features`, lit `requested` avant le défaut déclaré) ; `crates/6-tools/axle_project/src/workspace/builder.rs` (gardes `test_root_features_flag_does_not_reach_a_dependency`, `test_dependency_edge_enables_a_feature_and_two_edges_union`) ; `crates/6-tools/axle_cli/` (aucun `--no-default-features` ni syntaxe de retrait trouvé par recherche).
- **Docs** : `docs/src/getting-started/projects.md` (« Features »), `.claude/docs/overview/` (ports), `docs/src/toolchain/manifest.md`.
- **Ce qui bloque** : la CLI ne sait pas écrire un `false` demandé ; `fold_features` le sait déjà.
- **Garde** : un test CLI `--no-default-features` (ou `--features -nom`) qui éteint une feature `true` par défaut ; étendre `test_root_features_flag_does_not_reach_a_dependency`.
- **Taille** : S.
- **Dépendances** : aucune.
- > **À reconfirmer :** le choix de syntaxe (`--no-default-features` ou retrait par `-nom`) est une décision à prendre avant le code.

---

### 232. Moteur d'annotations unifié (`axle_attr`) — conception non construite, jamais prise

Trois mécanismes disjoints transportent le même concept — *un fait nommé attaché
à une déclaration* : (A) les annotations de surface (`@derive` désucré depuis une
table, `@link_name` reconnu par comparaison de chaîne, `@vectorize` / `@unroll`
portés par un enum recopié couche par couche) ; (B) les faits compilateur
(~40 champs sur `HirFunction`, câblés à la main) ; (C) les annotations de champ /
de classe — inexistantes. Aucune colonne ne partage une ligne de code avec les
autres : ni type commun « annotation résolue », ni registre qui sache où un nom
s'applique, quels arguments il accepte, qui le traite.

Un premier socle a été posé sous une **autre forme** que le plan
(`axle_sema_kernel::annotation` + la table des sept annotations en sema), ce qui
ferme trois de ses constats ; mais rien n'est porté sur le HIR (`AttrSet`),
`@vectorize` / `@unroll` restent hors du moteur, et `@target` / `@upsert` /
`@derive` y sont en forme `Free`.

**Ce qui le débloque est une décision de langage, pas de consolidation** :
réflexion (`std::reflect`), ORM (`@Entity`), une surface de champ annotée. Les
quatre annotations existantes marchent aujourd'hui — mal, mais elles marchent —
donc rien n'oblige un moteur sinon ce qu'il ouvre. Le préalable déjà posé est la
table d'ordonnancement des analyses (`hir_analyses/schedule.rs`) : le plan ne
doit **pas** re-proposer un ordonnanceur, il doit se raccorder à ce qui existe
(`verdict` / `Stamped`, la porte `read/` de codegen). Reprendre = trancher
d'abord la surface utilisateur.

**Où** : `crates/2-sema/axle_sema_kernel/src/annotation/` (le socle posé),
`crates/2-sema/axle_sema/src/hir_builder/annotation/mod.rs` (la politique Axle
sur ce moteur), `crates/0-base/axle_ast/src/declaration/mod.rs` (`LINK_SYMBOL`,
`TARGET`, `UPSERT`, `DERIVE`…), `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`
(l'ordonnanceur à réutiliser), `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/catalogue.rs`
(`RuntimeAttrSet`, côté codegen seulement).
**Docs** : `.claude/docs/overview/kernels/annotations.md` (le socle du noyau) ;
`.claude/audit/proposals/annotations/README.md` (conception, datée, non normative).
**Repro** : aucun (conception). Constat vérifié : aucun `AttrSet` ni `AttrRegistry`
sur le HIR ; le seul `AttrSet` est `RuntimeAttrSet`, côté codegen.
**Ce qui bloque** : une décision de langage sur la surface d'annotation (réflexion,
ORM, annotation de champ), pas un chantier de consolidation.
**Garde** : aucune ; à l'arrivée d'une vraie consommation, un échantillon par
annotation migrée.
**Taille** : L.
**Sévérité** : faible (dette de conception ; les quatre annotations marchent).
**Dépendances** : §292–§302 (ergonomie de surface), §15.5 (cohérence de syntaxe).

---

## SIMD

Les suites des vecteurs : builtins, validateur, dispatch.

### 8. SIMD — follow-ups

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **Un no-alias posé par l'auteur sur une *boucle*** — `@vectorize` /
  `@unroll` ship, et `@noalias` exists on a **parameter**
  (`axle_parser::declarations::functions::match_param_noalias_annotation` →
  `FunctionDecl.noalias`). What is not parsed is a loop-level hint feeding
  `!alias.scope` metadata. Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its not-covered list lives in
  [`simd/auto-vectorize.md`](../docs/simd/auto-vectorize.md).
- **La surface `VectorOp` reste entière d'abord.** Les conversions de voies,
  le shuffle à deux sources, `laneMin` / `laneMax` / `abs` / saturants /
  `mulHigh` / `dotPairs` / `leadingZeros` / `popcount` et `storeCompressed`
  sont en place pour les voies entières ; manquent encore :
  - la **négation et la valeur absolue flottantes** par voie (le doc de
    `emit::build_vec` d'`auto_vectorize` note que l'HIR ne porte aucun unaire
    vectoriel flottant, ce qui laisse scalaires les boucles qui en contiennent) ;
  - **`laneMin` / `laneMax` sur voies flottantes** (`llvm.minnum` / `maxnum`,
    avec la règle NaN à choisir) ;
  - la **conversion entier ↔ flottant** par voie (`convert` refuse une voie
    flottante, E0718).
- **Écriture de mots dans un `u8[]`** — à noter au catalogue d'`optimisations.md`
  §1.13 : rien n'écrit un mot de 32 bits dans un `u8[]` ni ne l'inverse d'un
  octet (`bswap` / `movbe` absents de tout binaire du corpus), donc l'ordre
  des octets est recomposé octet par octet.

- **Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/vector_builtins/mod.rs` (`lower`, `LaneMin` / `LaneMax` → `lanewise::lower_intrinsic`), `crates/0-base/axle_common/src/vectorize.rs` (`VectorizeHint`), `crates/3-codegen/axle_codegen/src/hir_codegen/loops/metadata.rs` (`attach_loop_metadata`, cité par `vectorize.rs`).
- **Docs** : `.claude/docs/simd/builtins/lanewise.md` (« Common rules » : `laneMin` / `laneMax` refusent un voie flottante, E0718), `.claude/docs/simd/builtins/convert.md`, `.claude/docs/simd/auto-vectorize.md`.
- **Ce qui bloque** : (1) `laneMin`/`laneMax` flottants : choix de la règle NaN (`llvm.minnum`/`maxnum`) à trancher ; (2) négation et valeur absolue flottantes : aucun unaire vectoriel flottant dans l'HIR ; (3) conversion entier ↔ flottant par voie : `convert` refuse une voie flottante (E0718).
- **Garde** : un `compile_pass` par opération avec sortie vérifiée sur une voie NaN ; un `compile_fail` pour l'opération non encore supportée.
- **Taille** : M (`laneMin`/`laneMax` flottants) ; M (conversion) ; S (négation).
- **Dépendances** : (1) décision NaN ; (3) §8 pour le `convert` flottant.
- **Alias de boucle** : aucun `alias.scope` n'est trouvé ; `VectorizeHint` ne porte qu'un `@vectorize` / `@unroll`. Le `@noalias` reste sur les paramètres (`FunctionDecl.noalias`). Lien à `§6.3 A-2`.
- **Écriture de mots dans `u8[]`** : à consigner au catalogue `optimisations.md` §1.13 ; aucun correctif ici.
- > **À reconfirmer :** l'entrée « négation et valeur absolue flottantes » n'a pas été recherchée séparément.

---

---

### 548. Pas de réinterprétation scalaire flottant ↔ entier (`f32` ↔ `u32`)

**Le fait.** Rien ne lit les bits d'un `f32` comme un `u32` ni l'inverse. Les vecteurs l'ont
(`u32x4.reinterpret(f32x4)`), les scalaires non. Trouvé dans Ludax à trois endroits :
`src/data/model/ieee.axle` reconstruit un flottant binaire « à la main » (signe, exposant,
mantisse), la table sRGB de l'affichage a d'abord été indexée par une racine carrée (trois `sqrt`
par pixel) puis par deux segments linéaires, faute de pouvoir l'indexer par l'exposant et les bits
hauts de la mantisse, et un hachage de flottant passe par une conversion.

**Ce qu'il faut.** `x.bits() : u32` / `f32.fromBits(u)` (et les jumeaux `f64` / `u64`), abaissés en
`bitcast`. Aucune sémantique à inventer : pas de trappe, pas de NaN canonique.

**Contournement.** `u32x4.reinterpret(f32x4.splat(x))[0]`, non mesuré.

**Garde.** Un `compile_pass` : `f32.fromBits(x.bits()) == x` pour des valeurs dont un NaN à charge
utile et `-0.0` ; un test d'IR : un seul `bitcast`.

**Mesure (blockland, 2026-11-12).** Un quatrième endroit, sur le chemin par pixel du jeu
`games/blockland` : `lightExp2` (`ludax/src/render/light/light_math.axle`), appelé une à trois fois
par pixel de brume. Faute de pouvoir écrire l'exposant d'un flottant, `lmathPow2Int` fabrique
`2^n` par onze pas d'élévation au carré ; dans l'IR `-O 3` (`axle 0.20.0-dev 9dff274`) cela fait
20 `select` et onze `fmul double` après une série dont dix `fdiv double` restent (119 lignes pour
la fonction). `lmathLog2D` normalise sa mantisse par une boucle de moitiés, pour la même raison.
Avec `f64.fromBits`, `2^n` est un décalage et un `bitcast`.

**Taille** : S.

### 549. SIMD manuel : les voies flottantes n'ont ni racine carrée ni lecture indexée

**Le fait.** En plus de ce que la liste « La surface `VectorOp` » ci-dessus note déjà (`laneMin` /
`laneMax` flottants, conversion entier ↔ flottant, négation), un noyau d'image écrit en `f32x8`
bute sur deux absences : `sqrt` par voie (`llvm.sqrt.v8f32`) et la lecture d'une table par un
vecteur d'indices (gather ; `optimisations.md` le cite pour l'auto-vectoriseur, pas pour la
surface manuelle). La boucle d'affichage de Ludax (accentuation, bloom, courbe de ton par table,
code sRGB par table, tramage) ne peut donc pas être écrite en SIMD manuel, et l'auto-vectoriseur
ne la prend pas (§640).

**Banc.** `tests/bench/game_numerics/display_compose` et `tonemap_srgb`.

**Taille** : S (`sqrt`), M (gather, avec sa précondition de bornes sur le vecteur d'indices).

**Dépendances.** La conversion flottant → entier par voie de la liste ci-dessus (un indice de
table sort d'un flottant).

### §872 — Numériques sûrs : finir le lot, `+ - *` reste bouclant 🟡

**Décision.** `+ - *`, `-x`, `+= -= *=`, `++ --` **bouclent** (modulo 2^bits), comme avant. Le
débordement exact (trappe) est rangé : un seul interrupteur,
`ArithOverflow::PLAIN_OPERATOR` (`PlainOverflow::Wraps` | `Traps`), lu par
`OverflowSafety::can_trap` / `permits_modular_rewrite` et par la table `ops/overflow.rs`. L'état
complet du débordement exact est sur la branche `shelf/exact-overflow`.

Le langage n'a pas d'opérateur bouclant (`+%` et ses variantes) : l'opérateur simple boucle, comme
`+` en release de Rust, et les méthodes d'intention (`wrappingAdd`, `saturatingAdd`, `checkedAdd`, …)
restent pour dire un autre sens.

**Pourquoi.** La trappe est dans le corps de la boucle : LLVM ne vectorise plus une réduction, et
aucune preuve d'intervalle ne sauve une somme sur des données. Mesuré en `-O3`, meilleur de 3 :

| Cas | Exact | Bouclant | Écart |
|---|---|---|---|
| somme `i32` sur 4M éléments | 194 ms | 76 ms | ×2,5 |
| somme `i64` d'éléments `i32` | 194 ms | 124 ms | +56 % |
| Collatz (`3*n+1`, `+1`) | 521 ms | 431 ms | +21 % |
| stencil 2D (`y*w + x`) | 202 ms | 202 ms | 0 |

Les compteurs `c++` (`for`, `while (i < n)`) et un `-x` gardé retombent à zéro contrôle ; le coût
est concentré dans les réductions et les produits sur des valeurs inconnues.

**Pour rouvrir : le contrôle différé d'une réduction** (`s = s + e`, `s` lu nulle part ailleurs dans le
corps, corps sans autre effet) : accumuler sans contrôle et vérifier une fois après la boucle, ce
qui rend la boucle vectorisable.
- Addends de signe connu (comptages, octets, `& 7`, non signés) : la somme est monotone, elle déborde
  à la fin si et seulement si elle a débordé en route. Sémantique « préfixe » inchangée.
- Addends de signe quelconque : il faut réordonner les additions, donc **décider** la sémantique
  d'une réduction. « Total exact » : trappe si le total mathématique ne tient pas (ne diffère que
  pour une somme qui déborde en route puis revient, de valeur finale juste). Accumulateurs larges
  pour `i32` (voies `i64`), compteur de débordements signé pour `i64`.
- Une somme d'éléments `u8` / `i8` / `i16` dans un `i64` tient toujours (la taille d'un tableau est
  bornée par l'espace d'adressage) ; pas `i32` (2^76).
Sera un `ArithFit`-like « contrôle différé » estampillé par sema et lu par codegen.

**Reste à faire (hors débordement exact) :**
1. Guard complet (`cargo test --workspace --no-fail-fast`, intégration, `-- --ignored`). Ré-épingler
   `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (`EXPECTED` / `EXPECTED_ENCODED`) avec les
   tailles que le test imprime ; replacer le plancher `bench_ir_floor` là où le bouclage l'abaisse.
2. Trous connus : `as` tronque en silence (choix assumé) ; build `--emit=object` saute E0605 ;
   lecture d'un champ borné vaut ⊤ ; fenêtre dans un corps générique jugée non spécialisée (faux
   E0820 possible) ; une arithmétique sur valeurs bornées pourrait garder sa fenêtre (`v + 1` →
   `i32<1..29>`).
3. Tests écrits pour la trappe, marqués `#[ignore = "guards PlainOverflow::Traps…"]` : à relancer avec
   `cargo test -p axle_sema --lib -- --ignored` quand `ArithOverflow::PLAIN_OPERATOR` redevient `Traps`.
4. **Commiter par thème** (opérateurs de débordement explicite, conversions, types bornés +
   contrats, ranges, contrôles sema « codegen ne casse jamais », corrections de bugs, docs) ; pas
   de push sans demande.

**Garde** : guard complet vert, `check_build_agreement` sans divergence, `alloc_balanced` vert.
**Taille** : L.

### §873 — LICM : `contains_refused_trap` garde un `_ => {}` sur `HirExprKind`

`hir_passes/loops/licm/invariance.rs` : le prédicat ne nomme que `ArithBinary` et `Unary`, le reste
tombe dans un joker, donc une variante qui porterait un piège n'est pas signalée par le compilateur.
Nommer toutes les variantes (ou passer par un parcours exhaustif) sans dégrader `is_hoistable_load`.
**Garde** : un test par variante piégeante dans `invariance.rs`. **Taille** : S.

### §874 — Deux portes construisent un `CheckedIntNarrowing`

`hir_builder/expr/dispatch/calls/intrinsics/checked_narrow.rs` (`narrowChecked<T>` / `T.exact`, juge
contre la plage du type) et `hir_builder/expr/coerce/window_store.rs` (marque un store non prouvé,
jugé plus tard par la preuve de fenêtre) bâtissent le même `HirCastExpr` avec des sémantiques
différentes. Extraire seulement le constructeur du nœud, pas la décision. **Garde** : les tests de
`checked_narrow.rs` et `window_contract.rs` restent verts. **Taille** : S.

### §875 — Méthodes sur la valeur lue dans `hir_analyses/bounds/range`

`carry.rs` (`operand_claim`, `arg_slot`, `proven_fit`), `narrow.rs`, `counter.rs` et
`driver.rs` (`bound_within_type`) sont des fonctions libres dont le sujet est une valeur
(`ProvenRange`, `ArithKind`, `Interval`) : à rendre méthodes de ces types (CONV-041) ; celles qui
passent un contexte restent libres. **Garde** : `cargo test -p axle_sema`. **Taille** : M.

### §876 — Les bras `HirType::Bounded { .. }` ajoutés à la main

Une douzaine de listes exhaustives (`layout_query.rs`, `shared_array.rs`, `value_gestures/contract.rs`,
`copy_shape.rs`, `slot_ownership.rs`, `subst.rs`, `field_cleanup.rs`, `reclaimable_ty.rs`,
`bounds/mod.rs`) portent un bras `Bounded` propre : à remplacer par un `peel_bounds()` à l'entrée là où
les bras sont identiques. **Garde** : les tests de ces modules. **Taille** : M.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §907 — Primary constructor in the class header (`class Point(pub x : i32)`) 🟡

REPRO: `class Point(pub x : i32, pub y : i32) { … }` is not parsed: the class header takes only `extends` and the `:` trait list, and the fields must be declared in the body with an explicit `constructor(…)` assigning each `self.x = x`. The LSP test `crates/6-tools/axle_lsp/tests/code_actions_gen.rs:L88-L105` still builds `class Point { x : i32 y : i32 }` with no header parameters.

**Needs explicit user approval before any work: new syntax (rule: never add syntax without approval).** The review proposes it (D7, §3.13); the decision is open.

**Guard**: a `compile_fail` sample on the current refusal, then a `compile_pass` sample for `class Point(pub x : i32)` with `Point(1, 2)` once approved; the sample pair must go red before the parser change.

**Where**: `crates/1-frontend/axle_parser/src/declarations/structs/class.rs` (class header), a synthesised constructor in sema (`hir_builder` class lowering), the formatter arm in `crates/1-frontend/axle_fmt`, docs `docs/src/recipes/oop.md` and `.claude/docs/language/` after approval.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, D7 (section 3.13 and the synthesis table). Not in the ledger before this entry.

### §909 — Read-only handle: `Shared<readonly T>` (write through a shared handle is unchecked) 🟡

REPRO (the review's claim, NOT reproduced in this lot: no build is run here, to be confirmed by running the sample): `class Cache { pub hits : i32; fn record(mut self) : void { … } }` with `let c : Shared<Cache> = share new Cache();`: `c.hits = 1` and `c.record()` compile through the handle; no `Shared<readonly T>` form exists (`grep Shared<readonly` in `.claude/roadmap`, `docs/src`, `.claude/docs` is empty; `readonly` is a field modifier only, `crates/1-frontend/axle_parser/src/declarations/structs/class.rs:241`). Two tasks writing one field through the handle are a race that the compiler does not detect.

**Needs explicit user approval before any work: new syntax (`share readonly x`, `Shared<readonly T>`).** The review's D6 second half (§3.4 fuite 4).

**Guard**: a `compile_fail` sample `readonly_shared_handle_field_write.axle` (pair with the existing `tests/samples/compile_fail/ownership/readonly_shared_param_field_write.axle` for the parameter case), red before the change.

**Where**: `crates/1-frontend/axle_parser/src/expressions/ownership_verb.rs` (verb), the type in `crates/0-base/axle_ast` and the readonly check in `hir_checks/ownership/receiver_mut.rs`.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (fuite 4, remedy 4) and D6. Not in the ledger before this entry.

### §911 — One copy verb `copy x` for every copyable type (class, array, `Shared`, `string`) 🟢

REPRO: today `copy` works on structs; an array copies through `[...xs]`, a class through its own `clone()` method, a `Shared` through an implicit ref-bump; `copy h` on a class is not a uniform protocol. Grep: `[...` spread in `crates/1-frontend/axle_parser`, `clone()` in `.claude/roadmap/features.md:3328-3351`. The review asks `copy x` as the universal gesture, with `[...xs]` deprecated as sugar.

**Decision to take first** (semantic change of the copy verb; syntax change needs approval).

**Guard**: a `compile_pass` sample that copies each of the four kinds through `copy x` and checks the copy is independent, plus a `compile_fail` for an uncopyable type.

**Where**: `crates/1-frontend/axle_parser/src/expressions/ownership_verb.rs`, the copy lowering in `crates/2-sema/axle_sema/src/hir_builder/expr/mem/`.

**Size**: L

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (remedy 5).

### §912 — Rounding family: one name per op (`round`, `floor`, `ceil`, `trunc`) instead of `floorToInt` / `ceilToInt` / `truncToInt` 🟢

REPRO: `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle:368-383` defines `x.truncToInt()`, `x.floorToInt()`, `x.ceilToInt()` next to `x.round() : i64`: two families of names for four siblings. Not in the ledger (grep `floorToInt` in `.claude/roadmap/`: no hit); §512 covers the size/length naming, not this family.

**Needs a decision and a deprecation path first (public stdlib name, user-visible).**

**Guard**: a `compile_pass` sample calling each of `round`, `floor`, `ceil`, `trunc` on a negative and a boundary value (saturation), and the deprecated `floorToInt` form still accepted with a warning until the rename lands.

**Where**: `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`, the native half in `crates/5-stdlib/axle_stdlib/native/`, the public page `docs/src/` numeric reference (generated; do not hand-edit).

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.14 (Rounding row).

### §913 — `const` as a local binding (`const x : T = v;` inside a body is refused) 🟢

REPRO: `fn f() : i32 { const k : i32 = 3; return k; }` is refused: the refusal `ERR_CONST_LOCAL_IS_LET` (`crates/1-frontend/axle_parser/src/messages.rs:383`, per the review's D1 table; `statements/mod.rs`). Not in the ledger (grep `const local` in `.claude/roadmap/`: no hit). The review proposes folding it like file-scope constants for layout temporaries.

**Decision first**: the keyword exists; the change is its scope (semantics), not a new spelling.

**Guard**: a `compile_pass` sample with a local `const` folded at compile time (an `i32` used as an array length), and the current refusal kept as a `compile_fail` for a non-constant initialiser.

**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`, `crates/2-sema/axle_sema/src/hir_builder/stmt/var_decl.rs` (the binding), const folding in `hir_builder/passes/`.

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.15 (item 2) and D1 table row 3.1.

### §914 — Parser scoria: nested type declarations (E0705), or-pattern bindings (E0001), `>>>=` lexed 🟢

REPRO (three items, grouped; each is a separate fix): (a) a `class` or `struct` declared inside a function or class body is refused with E0705 (`crates/2-sema/axle_sema/src/error/msg/unsupported.rs:96,103`); (b) `Some(x) | None` is refused with E0001 (`or_pattern_binding`, `crates/2-sema/axle_sema/src/error/msg/flow.rs:284`) even though a Rust-style rule ("every branch binds the same names and types") would accept it; (c) `>>>=` still lexes as a compound token (`crates/1-frontend/axle_lexer/src/token.rs:282`), which the review asks to refuse with a hint. None is in the ledger (grep `E0705`, `or-pattern`, `>>>=` in `.claude/roadmap/`: no hit).

**Guard**: per item, a `compile_pass` (nested class in a function body; or-pattern with the same bindings) or a `compile_fail` with the hint (`>>>=`), each red before its fix.

**Where**: (a) `crates/2-sema/axle_sema/src/hir_builder/`, the type-declaration lowering; (b) `crates/2-sema/axle_sema/src/error/msg/flow.rs:284` (the refusal site; the binding check that raises it is to be located with findery); (c) `crates/1-frontend/axle_lexer/src/token.rs`.

**Size**: M (a and b), S (c)

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.15 (items 3, 5, 18), and the decisions register P2-3, P2-5, P2-18.

### §948 — Field and class annotations are parsed and dropped: no ORM, no reflection by annotation 🟡

`HirField` and `HirTypeDef::Class` carry no attribute list, while the AST keeps `Annotation`s on `StructField` and `Declaration`. Any annotation on a field (`@Column("user_id") id : i64`) is validated by no one and lost at lowering, so no feature that reads annotations per field (an ORM mapping, a reflection table) can be written. The design is in `.claude/audit/proposals/annotations/04-reflexion.md`; the decision to build it is a language decision, not a consolidation one (see `annotations/README.md`).

Repro: `class User { @Column("user_id") pub id : i64; }` compiles and the annotation is gone at HIR level (no field in `HirField` to read it from).

**Guard**: a sema test that reads the annotation of a field back from the HIR once the field carries it, and a `compile_fail` sample for an unknown annotation on a field (refused, not dropped).

**Where**: `crates/0-base/axle_hir/src/program/model/` (`HirField`, `HirTypeDef::Class`); `crates/2-sema/axle_sema/src/hir_builder/annotation/` (the site table).

**Size**: L

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (mechanism C, I-5).

### §970 — The concurrency join and channel surface is not built: `TaskGroup`, `Task` combinators, generic `Chan<T>` with sender counting 🟠

The design's joining and channel surface is missing. `TaskGroup` does not exist in any crate; `Task::any`, `Task::race` and `Task::settled` do not exist; only `await all` / `Async::all` (a `Future<T[]>`) is shipped. The shipped channel is `Channel` with `UnboundedChannel` and `BoundedChannel`, and carries only `i32`; there is no sender count, so a channel never closes on its own and every producer must send a sentinel.

- **Repro (absent)**: `let g = new TaskGroup();` is an unknown class name. `new Chan<string>()` is an unknown class name.
- **Repro (channel)**: `concurrent.axle` has `class UnboundedChannel : Channel` (line 183) and `class BoundedChannel : Channel` (line 224); `__axle_stdlib_concurrent_UnboundedChannel_send(handle: i64, value: i32, …)` (`native/concurrent/channels.rs:242-249`). A channel of strings cannot be written.
- **Missing facts**: (1) a group that owns its spawned tasks and is `Closeable`, so that dropping it without `await` or `cancel` is E0511; (2) `new Chan<T>()` starts with zero senders; `sender()` / `clone()` increment, disposal decrements, and reaching zero closes the channel and wakes the readers; (3) a cancelled `recv()` consumes nothing (the registration and the take are one atomic step, or the deregistration precedes any take); (4) the loser of `Task::any` is cancelled.
- **Guard**: a `compile_fail` sample for E0511 on an unawaited `TaskGroup`; a `compile_pass` sample `concurrency/task_group_join.axle` that awaits 3 tasks in array order; `compile_pass/concurrency/chan_closes_on_last_sender.axle` (a `for (x of ch)` loop ends after 3 producers are disposed); a unit test that a cancelled `recv` leaves the queue length unchanged.
- **Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle`, `crates/5-stdlib/axle_stdlib/native/concurrent/`, `crates/4-runtime/axle_runtime/src/concurrency/coro/join.rs`, `axle_runtime/src/channel`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §5.2, §6, §7, §10 R1, §15.7, §16.

### §971 — No supervisor for a blocking FFI call, no FFI stack switch, no user-level cancellation 🟠

Three runtime pieces of the spec are absent: the supervisor that replaces a carrier stuck in an `extern "C"` call (case C), the switch to a system stack at that boundary, and `cancel()` with `CancelledException` observed at suspension points.

- **Repro**: a `spawn` task that calls a 200 ms blocking `extern "C"` call occupies its carrier for the whole call; a second spawned task scheduled on the same carrier waits for it. Nothing samples the carrier.
- **Missing facts**: a per-carrier "inside an external call" flag and progress counter set at the `extern "C"` boundary; a supervisor that creates a replacement carrier past the threshold (10 ms default, kept until measured); a cancellation flag checked at each suspension point, raising `CancelledException`.
- **Guard**: `compile_pass/concurrency/blocking_ffi_does_not_freeze_peers.axle` (two spawned tasks, one blocked in FFI, the other finishes within its deadline) and a `cancel()` sample where a cancelled `recv` raises.
- **Where**: `crates/4-runtime/axle_runtime/src/concurrency/carrier/`, `concurrency/stack/`, and the `extern "C"` lowering in `crates/3-codegen/axle_codegen/`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §2.2, §10 R3, §15.4, §15.5, §15.6, §18 b.

### §972 — `synchronized (a, b)` is refused; the shipped `Thread` lacks the spec's surface (priority, pin, name) 🟡

- **Repro**: `synchronized (from, to) { }` is a parse error at the comma: `parse_synchronized` (`crates/1-frontend/axle_parser/src/statements/jumps.rs:62-81`) takes one lock expression.
- **Second fact**: the spec puts `Thread` in `std::sys`; the shipped `class Thread` (`axle/concurrent/concurrent.axle:59`) has `run` / `create` / `join` and no `priority`, `pin` or `name`. The E0722 call-chain diagnostic of §11.2 is not verified in the current message.
- **Decision recorded**: priorities are a property of the task at launch, not a second type (spec §18 f). Deferred.
- **Guard**: a `compile_pass` sample `concurrency/synchronized_two_locks.axle` taking `(a, b)` in both argument orders without deadlock under 2 threads; a `compile_fail` parser sample for the refusal.
- **Where**: `crates/1-frontend/axle_parser/src/statements/jumps.rs`, `crates/2-sema/axle_sema/src/hir_builder/stmt/synchronized.rs`, `axle/concurrent/concurrent.axle`.
- **Size**: M.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §8.1, §9.2, §11.2, §18 f.

### §980 — Inline LLVM IR block `llvm<T>(…) { … }` inside `unsafe` 🟠

The stdlib routes some functions through libm or FFI where an LLVM intrinsic would be faster, and a developer has no escape hatch for hand-tuned IR. The construct is absent from the tree: no `llvm` token, no `ExpressionKind::LlvmInlineIr`, no `HirExprKind::InlineLlvm`, no codegen lowerer.

The decided design splits it. Sema types the boundary (named inputs, one blittable result type, an `unsafe` gate that reuses `ctx.in_unsafe()`), stamps `result_ty`, and never reads the body. Codegen wraps the verbatim body in a synthetic `alwaysinline nounwind` function, parses and verifies it through `axle_codegen_kernel`, links it and calls it. A malformed body must end as a typed `CodegenError`, never a panic. The v1 charset limit (no `#`, `$`, `\` in the body) is part of the design.

MINIMAL REPRO: `unsafe { llvm<f64>(x: f64, y: f64) { %s = fadd double %x, %y  ret double %s } }` is not accepted, because `llvm` lexes as an identifier and no form matches it. The same block outside `unsafe` gets no dedicated diagnostic.

MISSING FACT: the unsafe-gate `E0xxx` code is not allocated; the body-verifier diagnostic has no `error::msg` factory yet; the new HIR variant is a positional-bincode schema change (`CURRENT_SCHEMA_VERSION` bump and its `METADATA_VERSIONS.md` entry).

**Guard**: a `compile_pass` sample whose `fadd` block result is checked end to end in the run corpus; `compile_fail` samples for a block outside `unsafe`, an input type mismatch, a non-blittable result and a malformed body.
**Where**: `crates/1-frontend/axle_lexer/src/token.rs`, `keywords.rs`; `crates/1-frontend/axle_parser/src/expressions/prefix.rs`; `crates/0-base/axle_ast/src/expression/mod.rs`; `crates/0-base/axle_hir/src/expr/mod.rs`; `crates/2-sema/axle_sema/src/hir_builder/expr/inline_llvm.rs`; `crates/3-codegen/axle_codegen/src/hir_codegen/inline_llvm/mod.rs`; `crates/3-codegen/axle_codegen_kernel` (link entry).
**Size**: L
**Source**: `.claude/audit/proposals/language/inline-llvm-block.md`

### §984 — `T[]` aliases on assignment while `T[N]` copies: one rule, or a documented split 🟡

`let mut b = a; b[0] = 9; return a[0];` aliases on `i32[]` (refcount 9) and copies on `i32[4]` (refcount 1). The spelling decides today, and a large `T[N]` copied at assignment sits on the stack. A decision of language semantics comes first.

MISSING FACT: the decision (unify, or document the split), then the stamp of the copy-or-alias choice that codegen reads.

**Guard**: a `compile_pass` per shape with the observed value, and the docs page updated in the same commit.
**Where**: the assignment lowering in `crates/2-sema/axle_sema/src/hir_builder/` and the aggregate copy in codegen.
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 3)

### §991 — `use` gives a module and a symbol the same syntax; the reader needs the module list to tell them apart 🟡

`use std::io;` (module) and `use std::io::File;` (symbol) share one syntax, so the reader cannot tell which one a line imports without the list of library modules. The concept index needs two entries to explain it. The review's verdict: make the rule that already holds in practice (import a module for its free functions, a symbol for a type) the syntax itself, for example `use module std::text;` and `use type ArrayList;`.

MISSING FACT: a language decision between a keyword-marked form and the current one; then the parser and the resolution of the two forms.

**Guard**: a `compile_pass` for each form, a `compile_fail` for a `use` of a module written in the type form, and the docs page of the imports updated in the same commit.
**Where**: `crates/1-frontend/axle_parser/` (`use` declarations) and `crates/2-sema/axle_sema/` (name resolution of imports).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Le `use` qui est un symbole ou un module")

### §992 — `Console::println` duplicates the prelude `println` 🟢

Two spellings of one builtin: the scaffold of `axle new` writes `Console::println(…)`, the quick-start recommends `println(…)`. The review's verdict: keep `println` alone, or give `Console` members that the builtin does not have (for example `Console::read`, `Console::readLine`, a terminal width). A class that only duplicates a prelude word teaches the reader there are two things where there is one.

MISSING FACT: the decision (remove the class, or give it members the prelude lacks).

**Guard**: a sample that calls the surviving spelling, and the scaffold template of `axle new` updated to match.
**Where**: the prelude (`prelude.toml` policy), the `Console` declaration in the stdlib, and the `axle new` scaffold.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Les redondances")

### §993 — Annotation pages do not say what happens when the annotation is left out 🟢

The review asks, for each performance annotation (`@vectorize`, `@unroll`, `@float(fast)`, `@inline`, `@heat`), to write what happens if it is not written: the only information that lets a developer decide when to reach for it. Today the tour lists them under "Performance hints" at the end of the page.

MISSING FACT: the per-annotation text (the default behaviour without it), written for each annotation.

**Guard**: the docs page of the annotations carries the default-behaviour line for each annotation (checked by the doc check on that page).
**Where**: `docs/src/` (the performance hints section of the language tour) and `.claude/docs/language/` (annotations).
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Les annotations")

### §994 — `s.length` counts code points and `s.byteLength` counts bytes: the short word is the surprising one 🟢

The property that counts code points is named `length`, the one that counts bytes is `byteLength`. The review asks for `charCount` / `byteCount`, which says what each one counts. This is a breaking rename, to be done in a batch with its aliases.

MINIMAL REPRO: `let s : string = "é"; return s.length;` (expected 1 code point), `s.byteLength` (2 bytes). Re-measure on the binary before renaming.

MISSING FACT: the batch and the alias policy (the stem of a stdlib method is the mangling key, so the rename changes symbols).

**Guard**: a `compile_pass` on both properties with the new names, the old names kept as deprecated aliases for one version.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/` builtin properties (`builtin_properties.rs`), the stdlib text documentation.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 2, summary 6)

### §995 — File-level `const` is a synonym of `let` at the same level: remove `const` 🟢

The review says the two spellings are synonyms "there and nowhere else" and asks to remove the older one. Keeping both gives the reader two words for one concept.

MISSING FACT: the decision (which spelling survives; the review proposes `let`).

**Guard**: a `compile_fail` sample for the removed spelling with its diagnostic, and a `compile_pass` on the surviving one.
**Where**: the keyword table (`crates/1-frontend/axle_lexer/src/keywords.rs`) and the file-level declaration parser.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (keywords table, summary 5); also `LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md`

### §996 — `Random`, `Async`, `Float`, `Char`, `Console` are namespaces dressed as classes 🟡

They are classes with no user state that carry only `static fn` members. The convention document calls them a deliberate exception. The primitive receiver gate now admits `f32`, `char` and the unsigned widths, so `Float` and `Char` remain only for the producers (`Float::parse`, `Char::fromI32`). The review's verdict: keep them only where they earn their own members; otherwise a namespace or a free function is simpler, and `Console` duplicates `println`.

MISSING FACT: the decision per class (namespace, free function, or class with members); the producers of `Float` and `Char` need a home.

**Guard**: each class that is kept keeps a `compile_pass`; each one removed keeps the prelude word with a `compile_fail` for the old form.
**Where**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml` (`builtin_classes`), `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (`class Float`, `class Char`).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 6, section "Les fausses classes")

### §997 — `i64` has no octal rendering, while `i32` has `toHex`, `toBin` and `toOct` 🟢

The radix wrappers exist for `i32` and the unsigned widths, but `i64` has none for octal. The source comment states that none was added because the migrated facade never had one.

MINIMAL REPRO: `let n : i64 = 8; return n.toOct();` is refused (no such method on `i64`), while `let n : i32 = 8; n.toOct();` compiles (re-measure).

**Guard**: a `compile_pass` sample calling `toOct` on an `i64` with its expected text.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (the `i32` / `i64` radix section) and `axle_hir::primitive_methods`.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 7)

### §998 — Collections name the same act differently: `length` property against `size()` method, and `dispose()` meaning a logical clear 🟡

`string.length` and `arr.length` are properties while `ArrayList.size()` is a method, so the reader must know the type of the receiver before knowing whether there are parentheses. `StringBuilder.dispose()` is documented as "logical clear — the buffer is not released", while the word means release everywhere else; the resource vocabulary has four verbs for releasing.

MISSING FACT: the surface decision (one spelling for the length of a collection, one meaning for `dispose`), then the rename with its aliases.

**Guard**: a `compile_pass` per collection kind with the chosen spelling; the stdlib documentation pages updated in the same commit.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`dispose`), `axle/collections/` (`size`), `builtin_properties.rs` (`length`).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (points 1 and 5)

### §999 — `ArrayList`, `HashMap`, `HashSet` and `Path` need an import in every file, while `Future` is in the prelude 🟢

§300 covers `Thread` alone. The review's counter-argument: the language already keeps `sqrt`, `round`, `pow` out of the prelude because a program may define them; that argument does not apply to `HashMap` or `Thread`, and only marginally to `ArrayList` and `Path`. The review asks to measure the import cost (in smalt, `use` opens almost every file) before deciding.

MISSING FACT: the decision on the prelude policy for collections and `Path`, and the measure of the import cost on a real library.

**Guard**: a `compile_pass` program using each name with no `use` line, once the decision admits it; a `compile_fail` for the names kept out.
**Where**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml`.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (section "Le prelude")

### §1000 — Declarative refinement contracts (`@requires`, `@ensures`, `@non_null_when`) checked by the flow engine 🟠

No contract surface exists in the tree: the lexer, parser, AST and HIR have no `@requires`, `@ensures`, `@effect` or `@non_null_when`, and there is no `ContractSet` or `RefinementEnv`. The inference half of the same machinery exists (the difference-bound domain, the interval domain, the obligation store, the flow-sensitive consumer in `hir_analyses/bounds/relational/`), so the declarative layer is what is missing: a contract the compiler checks, instead of a fact it must rediscover.

MINIMAL REPRO: `l.get(i)` returns `T | null` even when `i >= 0 && i < l.size()` is proven at the call site; the caller pays the tagged representation and the `??` branch. Expected once `@non_null_when(index >= 0 && index < self.size())` exists: the call is refined, the tag is dropped.

MISSING FACT: the normalised `Contract` IR on `HirFunction`, the `refined` stamps read by codegen (`proven_non_null`, `bounds_proven`, `divisor_nonzero`), and the schema bump of the stdlib blob for the new field.

Staged in three paliers (2 to 4, each shippable on its own, each only narrowing): palier 2 is the intra-procedural non-null refinement with `@non_null_when` and `removeAt` invalidating the fact; palier 3 is the general attribute surface with `@requires`, `@ensures`, `@effect`, `@transitions`, the watchdog and the verification of contracts; palier 4 is inter-procedural propagation of `@ensures`. §485 (range types) mentions the same plan (its §4.4) but does not own it.

**Guard**: `compile_pass` samples of the refined `get` that run and return the right value; `compile_fail` for an unmet `@requires` (E0xxx to allocate); a cross-pass invariant "a removeAt between proof and use drops the fact"; a discharge fuzz target against a brute-force oracle on small integer domains.
**Where**: `crates/1-frontend/axle_lexer/src/token.rs` (`Token::At`), `crates/1-frontend/axle_parser/src/declarations/derive/` (attribute parser), `crates/0-base/axle_hir/src/program/model/function.rs` (`HirFunction`), `crates/2-sema/axle_sema/src/hir_analyses/` (a `refinement` pass row), `crates/3-codegen/axle_codegen/` (the stamp reads).
**Size**: L
**Source**: `.claude/audit/proposals/types-and-contracts/refinement-contracts.md`

### §1001 — An array literal does not coerce into a `T[]` parameter, so `takes([1, 2, 3])` fails while `let t : i32[] = [1, 2, 3]; takes(t);` works 🟡

The literal has type `T[N]` and the parameter wants `T[]`: the compiler already performs this « unsizing » at `let` and at `return`, but not at an argument. The review notes that smalt republished its glyph tables as functions to work round it (LIMITATIONS §2.15 of smalt).

MINIMAL REPRO: `fn takes(xs : i32[]) : i32 { return xs.length; }` then `return takes([1, 2, 3]);` (refused with E0001); the same through a `let` compiles.

MISSING FACT: the coercion rule at the argument door, which must be the same door as `let` and `return` (one rule, three doors).

**Guard**: a `compile_pass` calling a `T[]` parameter with a literal (exit code = length), and a `compile_fail` where the literal element types do not match.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/expr/calls/` (argument conversion) and the array literal lowering.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (section "Types")

### §1002 — Type aliases are not transparent: `type UserId = i64;` builds a one-field struct 🟡

`type UserId = i64;` creates its own `TypeId` and codegen materialises a struct with one field that wraps the target. It is neither a zero-cost synonym (which everyone expects from the word « alias ») nor a named newtype. The review's verdict: make the alias transparent, or name it `newtype`, which is what it is.

MISSING FACT: the surface decision (alias transparent, or the word `newtype` for the wrapper); then the lowering of `type` accordingly.

**Guard**: a `compile_pass` where an alias is passed to a function taking the target type, with the exit value pinned; a `compile_fail` for a newtype passed where its target is expected.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/` (type alias lowering), `crates/3-codegen/axle_codegen/src/hir_codegen/types.rs` (the one-field struct).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (section "Types")

### §1003 — `@derive` is refused on a `struct`, so value types such as `Vec3`, `Mat4` and `Rect` get no derived `equals` 🟡

`@derive` applies only to a concrete class: E0012 refuses it on a `struct`, an `enum`, a `fn`, an `exception` and a generic class. The diagnostic is clean; the missing capability is real: value types have to write `equals` by hand or do without it.

MISSING FACT: the decision to allow `@derive` on value types (`struct`, `enum`) with the same derivation rules, or to keep the refusal and document the manual form.

**Guard**: a `compile_pass` with `@derive(Eq)` on a `struct` and a `compile_fail` on an unsupported kind (the E0012 path kept).
**Where**: `crates/1-frontend/axle_parser/src/declarations/derive/` and the derive rules in sema.
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (section "Traits et génériques")

### §1004 — Failure channels and mutation return conventions are not one rule: an index fails four ways, and containers return four kinds of result 🟡

The same out-of-bounds index crosses the library through four channels: `xs[3]` aborts the process (uncatchable), `xs.get(3)` returns `null`, `xs.set(3, 7)` returns `false` and writes nothing, `xs.removeAt(3)` throws a checked `IndexOutOfBoundsException`. Container mutations also differ: `add` returns a `bool` that cannot be false, `put` returns nothing, `pop` a nullable, `removeAt` an exception. `??` and `getOrDefault` coexist on every read. The review's rule: absence = nullable, bug = abort, recoverable condition = `!`; one intention, one channel.

MINIMAL REPRO: `let xs : ArrayList<i32> = new ArrayList<i32>(); xs.add(10); let a = xs[3];` (abort), `let d = xs.removeAt(3);` (checked throw), `let b = xs.get(3);` (null).

MISSING FACT: the surface rule (which family owns which channel), then the renames with their aliases (for example `at` / `removeAtChecked` for the checked access).

**Guard**: a `compile_pass` per channel with the expected result; one `compile_fail` where a checked access is used without `!`.
**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/` (`arraylist.axle`, `hashmap.axle`), `crates/5-stdlib/axle_stdlib/axle/text/` (conversions).
**Size**: M
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-14, API-41, API-42, API-43)

### §1005 — Several grammars say the same thing differently 🟢

Each is a small surface inconsistency, reported by example: a `;` after the handler's last expression changes it from a value to a statement (E0001, the catch-all diagnostic); `throw NotFound(path)` works while `throw new NotFound(path)` is refused; `if 1 < 2` and `if (1 < 2)` both parse, and the formatter normalises one; a variant is written bare inside `match` and qualified elsewhere; `!` separates error types by comma, while `catch` and `| null` use a pipe; `@derive(...)` is positional, `@vectorize(width: 4)` uses a colon, `@link(symbol = ...)` uses equals; the enum backing sits in the supertype list (`enum Level : i8, Area`).

MISSING FACT: one accepted form per construct, decided item by item. The review's targets: the pipe for every union, `key: value` for named `@` arguments, and `enum Level(i8) : Area`.

**Guard**: a `compile_fail` per refused duplicate with its message, and a `compile_pass` per kept form; the formatter test for the normalised forms.
**Where**: `crates/1-frontend/axle_parser/` (expression and declaration parsers), `crates/6-tools/axle_fmt/` (normalisation).
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-15, API-16, API-24, API-28, API-32, API-34, API-36)

### §1006 — A `use` is valid only while the last segment of its path is unique in the whole library 🟡

`use std::math;` works while `math` is unique in the stdlib; a second `math` module in a dependency makes the same line fail (E0014) without any local line having changed. The validity of an import depends on global state, which is the non-locality the module system exists to prevent. The review's target: the full path only.

MINIMAL REPRO: a second module whose last segment is `math` next to `std/numeric/math`; `use std::math;` then fails.

MISSING FACT: the decision to drop short-path resolution, or to make the ambiguity an explicit error at the import site.

**Guard**: a multi-crate `compile_fail` where two modules share a last segment and the short `use` is refused with a message naming both paths.
**Where**: the `use` resolution in `crates/2-sema/axle_sema/` (module lookup) and the stdlib module table.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-33); `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (Modules and FFI)

### §1007 — `mut` on several parameters does not promise exclusive writes, while the name reads as Rust's `&mut` 🟡

`fn f(mut a : C, mut b : C)` called as `f(c, c)` compiles and writes through both names. The code is conservative (no `noalias` without a sole `own`), so there is no miscompile, but the word `mut` lies about its contract for a reader from Rust. The review offers two targets: write it down, or name the exclusivity (`unique a : C`, proven, versus `mut`, non-exclusive).

MINIMAL REPRO: `class C { pub n : i32; constructor() { self.n = 0; } }`, `fn f(mut a : C, mut b : C) : void { a.n = 1; b.n = 2; }`, `let c = new C(); f(c, c); return c.n;` (returns 2).

MISSING FACT: the decision (document the non-exclusive `mut`, or add a `unique` qualifier and its proof).

**Guard**: a `compile_pass` pinning the observed result; the docs page of parameters states the contract in the same commit.
**Where**: parameter prefixes in `crates/1-frontend/axle_parser/` and the ownership facts in `crates/2-sema/axle_hir_facts/`.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-09)

### §1008 — `join()` on a valid thread handle raises a checked exception on the happy path 🟡

`t.join()` is refused without `! IllegalStateException` or a `try` (E0005), although a join on a valid handle succeeds. The exception is meant for a double join. The review's target: `join` infallible on a valid handle, and the throw reserved for the double join with a distinct error type.

MINIMAL REPRO: `let t : Thread = Thread::run(work); t.join(); return 0;` (E0005 on `join`, may raise `IllegalStateException`).

MISSING FACT: the decision on the double-join error type, then the signature change of `join`.

**Guard**: a `compile_pass` that joins once without a declaration; a `compile_fail` for a double join with the distinct error.
**Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/` (`Thread`), the thread runtime join.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-19)

### §1009 — `E0001` is used for eight unrelated diagnostics, so no editor or team can cite one 🟡

A non-exhaustive `match`, a struct payload refused in an `enum`, a range with mixed kinds of bounds, a `catch` handler with no value: all report `E0001`. The review's target: one code per diagnostic (the format `E0501-use-after-move` shows it is feasible).

MINIMAL REPRO: `match c { SPACE => 1 }` (E0001, non-exhaustive); `enum E { P(S) }` with a struct `S` (E0001); `match c { 'a'..9 => 1 }` (E0001); `let x = parse(t) catch e { print("x"); };` (E0001).

MISSING FACT: the code allocation for each cause (the catalogue of `E0xxx` codes), and the migration of the messages.

**Guard**: a `compile_fail` sample per cause, each pinning its own code.
**Where**: `crates/2-sema/axle_sema/src/error/` (the code catalogue) and the sites that raise `E0001` for these causes.
**Size**: M
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-35)

### §1010 — Writing to the console has four entry points for one verb, with no rule for choosing 🟢

`print` and `println` are pre-imported builtins, `Console::print` and `Console::println` are runtime-class members, and `w.print` is a stream method. A beginner does not know which is « the right one ». The review's target: one entry point per intention (`println` for the console, a `Console.errorln` for errors, a `w.println` for a stream).

MINIMAL REPRO: the four lines `print("a"); println("b"); Console::print("c"); w.print("e");` all compile.

MISSING FACT: the decision on the console surface (see also §992 for `Console::println` alone).

**Guard**: a `compile_pass` for each kept entry point; the tour page lists them with one rule.
**Where**: `crates/5-stdlib/axle_stdlib/axle/` (prelude and `Console`), `docs/src/` (the console page).
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-39)

### §1014 — `synchronized` on a `Shared<T>` locks the object's identity, not the type 🟢

`synchronized` on a `Shared<T>` takes the lock of the object the handle designates, so two handles to the same object share one lock, and a handle that is not the designated object shares nothing with it. The review asks for the rule to be written in the surface (the lock is the identity of the object), and checked on a sample.

MISSING FACT: the decision that the monitor belongs to the object (not to the handle or the type), and a sample that shows two handles contending for one lock.

**Guard**: a `compile_pass` where two `Shared<T>` handles to one object enter `synchronized` in turn, with the exit code pinned; the docs page of `synchronized` states the rule.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/` (the `synchronized` lowering), `crates/6-tools/axle_cli/tests/integration/synchronized_monitor_ir.rs` (existing IR test).
**Size**: S
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (A-05)
