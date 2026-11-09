# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

Les entrées sont rangées par famille de défaut ; dans chaque famille, les 🟡
précèdent les 🟢. Les numéros `§N` sont stables et ne se renumérotent jamais.
Une entrée reste ouverte tant que son blocage décrit ci-dessous n'est pas levé
; celle qui est fixée en code se supprime.

| id | Titre | Sévérité | Zone |
|---|---|---|---|
| `§280` | Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie | 🟡 | sema · handle_flow |
| `§474` | `mut` sur un struct est copié par un constructeur, une cible de `spawn`, un `async fn`, un `extern "C"` ou un argument sans place | 🟡 | sema · paramètres / ABI |
| `§525` | Écrire dans un paramètre non `mut` compile | 🟡 | sema · hir_checks/ownership |
| `§516` | Une fonction `void` qui s'appelle en dernière instruction sans être éligible à la récursion terminale ne passe pas la vérification LLVM | 🟡 | sema · tail_expr / codegen · exit |
| `§482` | Une libération manuelle conditionnelle fuit sur le chemin qui ne l'exécute pas | 🟡 | sema · drop_insertion |
| `§524` | `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien | 🟢 | sema · hir_checks/ownership |
| `§526` | Réassigner un paramètre `mut` n'a pas le même effet pour une classe et pour un struct | 🟢 | sema · paramètres |
| `§527` | Une variable de `for … of` ou de ressource de `try` ne peut pas être écrite | 🟢 | sema · loops / try |
| `§529` | Un lien refusé par LLD termine `axle` sans message | 🟡 | codegen · lien en processus |
| `§108` | Handle dont l'index sort en `i64` garde sa place de registre | 🟢 | sema · drop_insertion / stdlib net |
| `§0.0` | `AsyncDropKind::of_value` rend `None` pour un tableau : résultat écarté sans libération | 🟢 | sema · launch_result / async_drop |
| `§174` | Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) | 🟡 | sema · launch_result |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | 🟢 | sema · instanciation |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | 🟢 | front-end · lexer |
| `§342` | Un local déclaré avant un `try` quand le site est un `throw`, ou dans le `try` extérieur, fuit au-delà d'un `finally` | 🟢 | sema · drop_insertion |
| `§344` | Le récepteur fuit quand le résultat en est une projection | 🟢 | sema · drop_insertion |
| `§345` | Supertraits génériques sans arguments de type ; slot de contrat sur une classe générique non lié | 🟢 | sema · traits |
| `§346` | Liaison de `for … of` lue après `set.remove(k)` : use-after-free non refusé | 🟡 | sema · stdlib |
| `§347` | `elementAt(slot)` public et non validé sur les collections | 🟡 | stdlib · collections |
| `§351` | Un nom d'instance est une chaîne que le résolveur doit relire | 🟢 | sema · generics |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | 🟡 | sema · traits |
| `§414` | TLS : tous les échecs indistinguables, timeout négatif non spécifié | 🟢 | tls |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | 🟢 | stdlib · macros |
| `§420` | Les cinq classes io tiennent un `FILE*` sans destructeur : fuite de fd quand l'objet vit dans un champ | 🟡 | stdlib · io |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | 🟡 | sema + codegen · generics × unwind |
| `§435` | Un launch refusé laisse les raises co-owned orphelins et le bloc d'args fui | 🟡 | codegen + runtime · spawn |
| `§468` | Un callee qui rend le binder d'une variante garde les payloads des autres variantes sans les libérer | 🟡 | sema · drop_insertion |
| `§469` | Le cache de spill d'argument tableau survit aux écritures d'élément, de champ et de local | 🟢 | codegen · args |

## Fuites et libérations de mémoire

### §420 — Les cinq classes io tiennent un `FILE*` sans destructeur : fuite de fd quand l'objet vit dans un champ 🟡

Les cinq classes io (`FileInputStream`, `FileOutputStream`, `BufferedReader`,
`BufferedWriter`, `PrintWriter`) tiennent un `FILE*` libc dans un champ `i64` et
ne libèrent rien au dernier drop. Une **variable locale** abandonnée sans
`close()` est déjà refusée (E0511, `Closeable`), donc la fuite vit dans les
formes qu'E0511 ne couvre pas : un objet rangé dans un **champ** ou un global,
dont le teardown de la classe ne ferme pas le descripteur. Un serveur qui garde
des fichiers ouverts dans un objet long-vivant épuise sa table de descripteurs.

**Où** : `crates/5-stdlib/axle_stdlib/axle/io/io.axle` (les cinq classes, un champ `handle : i64`, aucun `drop()`), contre `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/` (le teardown d'une classe est synthétisé depuis ses **champs**, et un `i64` n'own rien) et `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs` (`__release` n'est enregistré que pour une classe **handle** — celle qui déclare une méthode d'instance native ; ces cinq classes n'en déclarent aucune, donc le mécanisme `__release` ne les atteint pas).

**Docs** : `.claude/docs/stdlib/io.md` (le contrat manuel « close() »), `.claude/docs/stdlib/net.md` (le drop ferme), et E0511 (`errors/codes/ownership-and-bounds.md`).

**Repro** : un champ `r : BufferedReader` sur un objet qui survit à la fonction qui l'a ouvert, sans `close()` sur aucun chemin — le descripteur reste ouvert jusqu'à `exit`.

**Ce qui bloque** : deux voies, toutes deux plus qu'un one-liner.
(a) Porter un **destructeur** à travers les métadonnées stdlib : le build doit exporter le `drop()` de la classe (donc `CURRENT_SCHEMA_VERSION`, `METADATA_VERSIONS.md` et la reconstruction des quatre staticlibs), et la synthèse utilisateur doit le matérialiser en `HirFunctionKind::Destructor` alors qu'elle ne crée que `Method` / `Constructor`. (b) Faire passer les cinq classes sur le **circuit handle natif** (`handles::register` + `__release`), ce qui déplace leurs corps `.axle` vers des shims Rust. Déclarer `__release` sur une classe `RegularHeap` ne suffit pas : `register_handle_teardown` sort tôt sur `stdlib_handle_classes`, et la classe n'y entre pas sans méthode d'instance native. La politique doc est tranchée : le drop ferme, `close()` reste la porte idempotente et E0511 garde les locaux.

**Garde** : un test de surface « drop sans close » par classe, sur un objet rangé dans un champ — plus `io.md` mis à jour pour dire que le drop ferme.

**Sévérité** : 🟡 (fuite de descripteur sur la forme champ/global).

**Dépendances** : §417 (le filet du même build stdlib).

### §474 — `mut` sur un struct est copié par un constructeur, une cible de `spawn`, un `async fn`, un `extern "C"` ou un argument sans place

Un paramètre `mut` de type **struct** est l'adresse du stockage de l'appelant : une fonction,
une méthode ou un appel de trait écrit chez l'appelant, `p = S { … }` compris
(`hir_passes/dispatch/param_passing/`, `.claude/docs/memory/ownership/aggregates.md`). Ce qui
reste passe encore par copie, sans diagnostic :

| Forme | Repro | Résultat |
|---|---|---|
| `mut` struct d'un constructeur | `constructor(mut p : P) { p.x = 1; }` puis `new H(a)` | `a.x` inchangé |
| `mut` struct d'une cible de `spawn` | `let t = spawn task(a);` avec `fn task(mut p : P)` | `a.x` inchangé ; la fonction garde la copie à chaque appel, même direct |
| `mut` struct d'un `async fn`, d'un `extern "C"` | idem | copie |
| argument sans place | `bump(make())` | copie cachée, aucune erreur |

**Ce qui bloque** : les constructeurs, cibles de `spawn` et `async fn` ont pour appelants des
sites d'allocation, une tâche et un cadre de coroutine qui possèdent leur copie. Pour le dernier
cas, le refus d'un argument sans place sous un paramètre `mut` suffirait.

**Garde** : un `compile_pass` par forme qui lit l'écriture en code de sortie
(`tests/samples/compile_pass/structs/mut_param_*.axle` pour le struct) ; un `compile_fail` pour
l'argument sans place.

**Sévérité** : 🟡 (écriture perdue en silence, sur des formes plus rares que le struct libre).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/dispatch/param_passing/stamp.rs`
(`passing_of`, `spawn_targets`), `crates/0-base/axle_hir/src/program/model/function_methods.rs`
(`admits_by_address_params`), `.claude/docs/memory/ownership/aggregates.md`.

### §524 — `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien

```axle
fn inc(mut v : i32) : void { v = v + 1; }
let mut k = 1;
inc(k);              // k vaut toujours 1 : la valeur est un mot, copiée
```

Le passage par valeur est voulu. Ce qui ment est la signature : `mut` promet une écriture chez
l'appelant que rien ne fait, et la doc le disait jusqu'ici d'un scalaire.

**Ce qui bloque** : rien ; refuser le préfixe `mut` sur un paramètre dont le type est un scalaire
ou un énum sans champ, dans `hir_checks/ownership/mutate.rs`, avec un code d'erreur du catalogue.
Un paramètre reste réassignable dans son corps sans `mut` (`lower_param`).

**Garde** : un `compile_fail` ; le CHANGELOG le dit en Breaking.

**Sévérité** : 🟢 (une promesse trompeuse, aucune miscompilation).

### §525 — Écrire dans un paramètre non `mut` compile

```axle
fn w_struct(p : P) : void { p.x = 99; }   // écrit une copie
fn w_class(c : C) : void { c.n = 99; }    // écrit chez l'appelant
```

Le contrat « lecture seule » d'un paramètre ordinaire n'est contrôlé que pour `self` (E0283).
Le même geste fait deux choses selon le type, sans alerte. `keywords.md` et `aggregates.md` le
disent « pas encore appliqué ».

**Ce qui bloque** : étendre `hir_checks/ownership/receiver_mut.rs` à tout paramètre `Borrowed`
(écriture directe, appel `mut self`, argument prêté en `mut`), et migrer ce que le corpus écrit
dans un paramètre non déclaré `mut`.

**Garde** : un `compile_fail` par forme (champ, élément, appel `mut self`), plus le balayage du
corpus.

**Sévérité** : 🟡 (un contrat annoncé et non appliqué).

### §526 — Réassigner un paramètre `mut` n'a pas le même effet pour une classe et pour un struct

```axle
fn rebind(mut c : C) : void { c = new C(); }     // classe : seul le nom local change
fn reset(mut p : P) : void { p = P { x : 0 }; }  // struct : écrit chez l'appelant
```

Un paramètre `mut` de classe est un pointeur passé par valeur : réassigner le nom ne touche pas
l'appelant. Pour un struct, le nom est l'adresse du stockage de l'appelant et `p = …` l'écrit.
Deux sens d'un même `mut` sur une réassignation.

**Ce qui bloque** : une décision : refuser `c = …` sur un paramètre `mut` de classe, ou le
documenter comme la différence entre un objet et une valeur.

**Garde** : un `compile_fail` si refusé, sinon une phrase dans `keywords.md` et un sample qui
fige le comportement.

**Sévérité** : 🟢.

### §527 — Une variable de `for … of` ou de ressource de `try` ne peut pas être écrite

```axle
for q of points { q.x = 5; }   // E0004, et aucun `let mut` à écrire sur q
```

La variable de boucle est immuable parce qu'une écriture dans le nœud phi serait perdue
(`hir_builder/stmt/loops.rs`) ; la raison ne vaut que pour un élément struct. Pour un élément de
classe, `q.x = 5` écrirait l'objet, et seul `q.bump()` (`mut self`) passe. Une ressource de `try`
est un `let` immuable de la même façon.

**Ce qui bloque** : une décision de syntaxe (un marqueur `mut` à la variable de boucle) ou de
règle (n'interdire que l'élément struct).

**Garde** : un `compile_pass` qui écrit un champ d'un élément de classe.

**Sévérité** : 🟢.


### §516 — Un appel récursif en position terminale d'une fonction `void` que le rewrite de récursion terminale refuse ne passe pas la vérification LLVM 🟡

Une fonction `void` dont la dernière instruction est un appel d'elle-même, et que
`self_tail_call` ne réécrit pas (un paramètre `own` : `is_tre_shadowable` le refuse), garde
`return f(…)` dans son corps ; codegen lui répond `ret i8 0` dans une fonction `void`.

**Repro** :
```axle
class Node { pub v : i32; constructor() { self.v = 0; } }
fn rec(own a : Node, n : i32) : void {
    if (n == 0) { return; }
    a.v = a.v + 1;
    rec(a, n - 1);
}
fn main() : i32 { let a = new Node(); rec(a, 3); return 0; }
```
`axle build` : `LLVM error: module failed LLVM verification: Found return instr that returns
non-void in Function of void return type! ret i8 0`. Une fonction non récursive qui finit sur un
appel `void` (`fn wrap(mut a : Acc) : void { a.total = 5; bump(a); }`) compile.

**Garde** : un `compile_pass` de la fonction ci-dessus avec `EXPECTED_EXIT: 0`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/exit/clean.rs` (`emit_function_exit`
reçoit `TailExpr { value: Some(unit) }`), et la passe qui range cet appel en `Return(Some(call))`.

### §482 — Une libération manuelle conditionnelle d'un local non nullable fuit sur le chemin qui ne l'exécute pas 🟡

`collect_explicit_freed` et `collect_transition_consumed` retiennent le backing dès qu'ils
voient un `drop local` ou un `share local`, **quel que soit le chemin**. Quand la consommation
est conditionnelle, la libération de portée est retirée sur les deux chemins, et celui qui n'a
pas consommé fuit.

```axle
let mut a : i32[] = new i32[20000];
if (cond()) { drop a; }        // cond() faux : a n'est libéré par personne
```
```axle
fn go(x : i32) : i32 {
    let c = new C();
    if (x > 0) { let s : Shared<C> = share c; }
    return 0;                    // x <= 0 : c n'est libéré par personne
}
```
Un `return` placé avant le `drop` est le même défaut : la sortie anticipée ne libère rien.
Le passage à un consommateur `own` (`if (c) { release(a); }`) a la même fuite silencieuse, et
`share` aussi : `collect_moved_out` et `collect_transition_consumed` retiennent le backing
quel que soit le chemin.

**Ce qui est tranché** : une libération sur un seul chemin s'écrit `x = null` sur un local
`T | null`, qui possède ce qu'il tient tant qu'il n'est pas null (`let mut a : i32[] | null`,
`if (cond()) { a = null; }`). Le type est le contrat que la variable peut être vide ; la
libération de portée teste la nullité. Cette voie marche pour un local (garde :
`tests/nullable_owner_release.rs`). `drop` d'un opérande nullable est refusé (`E0001`).

**Ce qui reste** : un local **non nullable** libéré sous un `if` fuit encore en silence. La
réponse est un refus à la compilation, qui demande de distinguer « libéré sur certains chemins »
de « libéré partout » : le treillis de flux joint `Dropped` à tout état en `Dropped`
(`flow/state.rs`, `BindingState::join`), donc l'information est perdue au join. Même défaut pour
`share local` sous condition.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/collectors.rs`,
`.../drop_insertion/ledger/withheld.rs`, `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/state.rs`.

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« Withholdings »),
`.claude/docs/memory/runtime/destructors.md` (« An explicit `drop` »), `docs/src/memory/memory.md`.

**Garde** : un `compile_fail` pour `if (c) { drop a; }` sur un `T[]` non nullable ; un
`compile_fail` pour `share` sous condition.

**Sévérité** : 🟡 (fuite sur une branche, jamais un double free).


### §280 — Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie 🟡

La libération d'un handle de tâche abandonné lit `Unread::EveryPath`, le dual de
l'ensemble d'E0769, joint par **intersection** : un refus peut reposer sur un chemin
qui abandonne un emprunt, une libération non, puisqu'elle est émise à *chaque* sortie
de portée.

Un handle vit aussi dans un élément de `Future<T>[]`. Un tableau drainé en partie
(`await fs[0]`, `fs[1]` jamais lu) fuit l'élément abandonné : la libération est
enregistrée par local scalaire et la marche ne peut pas nommer un élément du tampon.

La forme copie déclarée (`let h = g;`) est corrigée : une copie transfère le même
handle à un second nom, la réservation suit le propriétaire du handle, et une lecture
par n'importe quel nom solde l'ensemble des alias — un cancel est dû exactement quand
aucun nom ne le lit sur aucun chemin. La cible d'une copie déclarée meurt au plus tard
avec sa source, donc un cancel à la sortie de la source ne trouve aucun nom survivant.
Le recouvrement par affectation (`h = g;`) reste en fuite : les durées de vie des deux
noms n'y sont pas ordonnées, et la réservation est abandonnée plutôt que d'émettre un
cancel sous un nom survivant.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/flow.rs`
(`Flow::rebind`, `Flow::settle`, `Flow::revive_release`),
`crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/walk/alias.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/walk.rs`,
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handles/abandoned.rs`
(`abandoned_future_handles`).

**Docs** : `.claude/docs/concurrency/handle-space.md` (« An abandoned task reads as
consumed »), `.claude/docs/sema/transforms/drop-insertion.md` (« Off-ledger
releases »).

**Repro** : `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; let v = await fs[0];`
puis aucune lecture de `fs[1]` : le HIR n'émet aucun `cancel_future_handle` pour
l'élément abandonné.

**Ce qui bloque** : le registre des libérations est indexé par `LocalId` et
`emit_dec` construit l'opérande depuis ce local. Nommer un élément demande une entrée
par élément (local + index constant) et une instruction par élément, donc une
modification de `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/decl.rs`
et `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/emit_dec.rs`.

**Garde** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handles/abandoned.rs` —
`test_abandoned_handle_copy_with_neither_name_read_is_cancelled_once` (forme copie,
corrigée), `test_abandoned_handle_copy_read_through_one_name_is_not_cancelled`
(contrôle anti-double-libération),
`test_abandoned_handle_partly_drained_array_element_is_not_cancelled` (épingle la
forme restante, à faire virer en cancel par élément).

**Sévérité** : 🟡 fuite (jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; lié au refus E0769 (`.claude/docs/errors/codes/concurrency.md`).

### §108 — Un handle dont l'index sort en `i64` garde sa place de registre 🟢

```axle
fn ask(sock : Socket, path : string) : Wire ! IOException {
    let inp : SocketInputStream = sock.getInputStream();
    return new Wire(inp.rawHandle(), false);   // l'index survit à `inp`
}
```

**Où** : `crates/0-base/axle_hir/src/naming/handles.rs` (`HANDLE_RAW_INDEX_METHOD`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/collectors.rs`
(`collect_handle_index_escapes`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/ledger/release.rs`
(`Withheld::HandleIndexEscaped`).

**Docs** : `.claude/docs/memory/runtime/destructors.md` ; `.claude/docs/memory/tiers/overview.md`
(la place de registre d'un flux) ; `HandleIndexEscaped` est décrit dans
`.claude/docs/sema/transforms/drop-insertion.md` (« Withholdings », point 4).

**Repro** : le bloc ci-dessus. `rawHandle()` rend l'index du registre comme un `i64`,
et rien dans le HIR ne suit un nombre : le `Wire` le lit après la sortie de `ask`.
`drop_insertion` retire donc la libération de `inp` (`Withheld::HandleIndexEscaped`).
La rendre à cet endroit ferait reconstruire deux fois la même `Box` si l'index est
recyclé (SIGSEGV, mesuré sur `net/http_loopback_pipelined_two_messages.axle`).

**Ce qui bloque** : le prix est une place de registre par flux, jamais rendue. Le
`Wire` ne porte qu'un nombre, donc la passe n'a aucun nom à suivre. Le correctif est
que le `Wire` porte la propriété : soit un `Wire` qui prend le flux lui-même (`own
SocketInputStream`) et devient le nom suivi, soit un `i64` typé dont la construction
est un transfert que `moved_out` reconnaît.

La première voie coûte plus qu'il n'y paraît. `Wire` est public (TLS l'utilise aussi)
et ses appelants (`new Wire(inp.rawHandle(), false)`, quatre échantillons réseau)
devraient migrer. Aucun mécanisme ne fait non plus relâcher par le destructeur d'un
objet son champ de type handle-classe : le teardown n'est enregistré que pour un local.

**Garde** : `crates/6-tools/axle_cli/tests/integration/handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
épingle que `ask`, qui lie deux flux, ne libère que celui de sortie : l'index du flux
d'entrée part dans le `Wire`. Le test compte une libération dans `ask` : deux serait
le défaut (la place rendue sous le lecteur), zéro la sur-correction. Il doit rester
vrai après le correctif, qui est que le teardown du `Wire` libère le flux d'entrée,
épinglé sur le `Wire` et non comme un compte dans `ask`.

**Sévérité** : 🟢 (une place de registre par flux, fuite bornée, jamais de double
libération).

**Dépendances** : aucune.

### §0.0 — `AsyncDropKind::of_value` rend `None` pour un tableau : un résultat écarté fuit 🟢

Un `T[]` rendu par une tâche dont personne ne consomme le résultat, un `Future<T[]>`
écarté et l'élément d'un `join` passent par `AsyncDropKind::of_value`, qui rend `None`
pour un tableau. Un `SpawnResult::Discarded` `T[]` est, lui, libéré par le thunk
(`result_release`) ; restent ouvertes les formes que ce chemin ne couvre pas :
l'`unclaimed_release` d'une tâche, un `Future<T[]>` écarté et un élément de `join`.

**Où** : `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncDropKind`,
`of_value`, `abi_discriminant`) ; `crates/4-runtime/axle_runtime/src/concurrency/coro/types.rs`
(`ResultDrop`, qui ne porte ni `Array` ni la marche par élément) ;
`crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs` (`ResultRelease`).

**Docs** : `.claude/docs/concurrency/async-world.md` (« A frame's owned fields are
released on every teardown path, cancel included ») ; `.claude/docs/codegen/lowering/concurrency.md`
(« The teardown descriptor »).

**Repro** : un `Future<i32[]>` issu d'une `async fn` qui rend un `T[]` (`new T[n]`),
jamais attendu : `of_value` ne nomme aucune libération pour son résultat.

**Ce qui bloque** : le discriminant d'ABI `ASYNC_DROP_ARRAY` existe (un thunk par type
d'élément, utilisé par les champs de frame), mais `ResultDrop::from_abi` ne le décode
pas, et il n'y a pas de libération côté résultat : `ResultDrop` ne connaît que
`String`, `Shared` et `Owned`. Il faut y porter la libération par tableau, donc une
variante d'`AsyncDropKind` sérialisée (CONV-005), une montée de
`CURRENT_SCHEMA_VERSION` et la reconstruction des quatre staticlibs. C'est un
changement d'ABI : il attend un go.

**Garde** : `--alloc-stats` ne peut pas être l'oracle — la redirection ne réécrit que le
module utilisateur, donc après correction la libération est faite par le runtime,
non comptée, et le compteur annoncerait une fuite même réparée. Ce qui reste
observable dans le corpus est la moitié « pas de double libération, bonne valeur » ; la
fuite se mesure en RSS sur un gradient de résultats écartés, hors processus.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; le changement d'ABI est à arbitrer, et touche
`CURRENT_SCHEMA_VERSION` (voir `reference.md`, tripwires §14).

### §466 — Un pool de cellules réutilisées fuit ses cellules déplacées : la remise en place d'une grille grandit sans fin 🟡

`DataGrid` (zaffre) réutilise les cellules d'une passe à l'autre : `kept` rend
l'indice d'une cellule inchangée (et retire son slot en écrivant `ids[j] = -1`),
puis `build` recopie `spare[n] = w` et `cells[i] = spare[i]`. L'objet que
`cells[i]` écrasait n'est libéré par personne : la preuve de reclaim d'élément
refuse les deux stores, parce que `w` vient de `fetch`, qui peut rendre
`self.cells[j]` — un `returned_storage` justement `Unproven` — et parce que la
boucle de recopie lit un tableau candidat dans un autre.

Mesuré sur netaudit : RSS passe de 30 Mo à 92 Mo en 60 s (~1,2 Mo/s), inchangé
après le correctif qui libère `Rebuilt.kid` (le producteur par dispatch de trait).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/reclaim_proof.rs`,
`elements/element_reclaim.rs`, et l'application `vendor/zaffre/src/widgets/datagrid.axle`.

**Repro** : `cargo build` puis lancer netaudit une minute et échantillonner
`/proc/<pid>/status` (`VmRSS`) ; le HIR de `DataGrid.build` ne porte aucun
`reclaim_slot` sur `self.field#19`/`#22` (les deux tableaux de cellules), et un
interposeur `LD_PRELOAD` de `malloc`/`free` attribue les blocs perdus aux tableaux
`new dyn Widget[N]` du pool (il avorte sous préchargement — l'attribution
tient donc au HIR, pas à la mesure).

**Ce qui bloque** : le protocole de réutilisation (« `kept` retire le slot qu'il
rend ») est un fait sur `ids[j] = -1` qu'aucune analyse ne porte. Il faut soit un
fait de move à granularité d'élément (le slot retiré cesse d'être un nom), soit
une annotation de handover sur le couple `kept`/`build` — la preuve actuelle est
par place et par corps, et ne peut pas voir qu'un slot lu dans une boucle a été
rendu.

**Garde** : un sample de la forme exacte (`ALLOC_BALANCED`), plus la mesure RSS
sur netaudit hors corpus.

**Sévérité** : 🟡 (fuite sur un chemin correct ; le programme ne double-libère pas).

### §467 — netaudit s'arrête au bout de 10–30 s : index hors bornes sur une longueur 0, ou SIGSEGV 🟡

Un programme réel (netaudit, `~/Documents/personel/axle-netaudit`) meurt dans
environ une exécution sur deux, entre 10 et 30 s, soit sur
`axle: index 412 out of bounds for length 0`, soit par SIGSEGV sans message.
Le taux est **le même sur le compilateur d'avant ce lot** (4/6 sur des
exécutions de 30 s) et avec la règle des bindings différés désactivée
(3/6) — il ne vient donc d'aucun des correctifs de ce lot, mais il reste un
plantage reproductible d'un programme Axle.

**Où** : non établi. Le message est le contrôle de bornes d'Axle ; une longueur
0 sur un tableau qui devrait être rempli oriente vers une lecture `/proc` qui
rend zéro entrée (course avec le noyau), ou vers un tampon libéré dont l'en-tête
est relu.

**Repro** : `axle build` sur le projet, puis lancer `target/netaudit` une
trentaine de secondes, plusieurs fois.

**Ce qui bloque** : réduire à un sample déterministe — le programme est externe
et dépend de l'état de la machine. Une fois la cause nommée, elle a sa place ici
avec son sample et son `EXPECTED_EXIT`.

**Garde** : aucune tant que la cause n'est pas réduite ; ensuite un sample
`compile_pass` à `EXPECTED_EXIT: 0` qui reproduit la forme de la lecture.

**Sévérité** : 🟡 (arrêt du programme ; pas de corruption silencieuse constatée).

### §468 — Un callee qui rend le binder d'une variante garde les payloads des autres variantes sans les libérer 🟡

`fn pick(s : Slot, other : i64) : Guard { return match s { Slot::A(x) => x, Slot::B(y) => new Guard(other) }; }`
rend le payload de `A` : le callee en prend la possession, et le caller abandonne
l'enum (sa libération est retenue, `store_away` marque le paramètre `Sole`). Quand
le scruté porte la variante `B`, le payload de `B` n'est rendu ni libéré par
personne : le callee ne lie `y` que pour ne pas l'utiliser, et le caller a
renoncé à l'enum.

**Où** : `crates/2-sema/axle_hir_facts/src/ownership/param/store_away/payload_transfer.rs`
(`Keep::Sole` posé dès qu'une arme rend son binder), lu par la libération du
caller dans `drop_insertion`.

**Repro** : une enum `Slot { A(Guard), B(Guard) }` dont `Guard` a un `drop()` qui
incrémente une cellule `libc_malloc`, `pick(Slot::B(new Guard(cell)), cell2)` dans
un bloc, puis lecture de `cell` : elle vaut 0 (le `Guard` de `B` n'est jamais
détruit) au lieu de 1. Aucun double free, aucun crash.

**Ce qui bloque** : la libération des variantes non rendues doit migrer côté callee
(un `DropEnumPayload` par arme qui ne rend pas son binder) ou le caller doit garder
la libération conditionnelle à la variante.

**Garde** : un sample `compile_pass` à `EXPECTED_EXIT: 0` qui lit la cellule du
payload non rendu et exige 1, avec `// ALLOC_BALANCED`.

**Sévérité** : 🟡 (fuite sur un chemin correct ; le sens sûr).

## Concurrence et runtime

### §174 — Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) 🟡

Le résultat `string` d'une entrée de `Thread` est désormais libéré par le worker :
`returns_owned_string` reconnaît un paramètre `own : string` rendu tel quel, donc
l'entrée qui rend à l'appelant le tampon qu'il a transféré est prouvée, et le
thunk le libère par `AsyncDropKind::String`. Les autres formes nommées étaient
déjà couvertes : `T[]`, struct à destructeur, classe handle et objet possédé
rendu par un paramètre `own` (`HirSpawn::result_release`).

Quatre formes restent laissées en fuite **délibérément**, car une libération
fautive serait un double free (`handles::release` reconstruit un `Box`) :

- un tuple à champs possédés (aucune arm de `release_of`, `AsyncDropKind::of_value` rend `None`) ;
- un retour d'alias `return p;` depuis une entrée dont rien ne prouve la
propriété (provenance `Unproven`) ;
- une entrée par slot de trait ou valeur de fonction (pas de propriétaire unique résolu, E0748) ;
- une entrée `async fn` (`CoroCreate` que `launched_hands_over` refuse).

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/launch_result/proofs.rs`
(`CalleeVerdicts`, `call_hands_over`) ;
`crates/2-sema/axle_sema/src/hir_analyses/memory/thread_result_release.rs` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/fate.rs`
(`thread_result_walk`).

**Docs** : `.claude/docs/concurrency/thread-world.md` (le résultat d'une entrée de
`Thread`) ; `.claude/docs/sema/analyses/lowering-stamps.md` (`HirSpawn::result_release`).

**Repro** : une entrée de `Thread` qui rend un tuple à champs possédés, un alias
`return p;`, une entrée atteinte par slot de trait, ou une `async fn` : personne
ne libère le résultat.

**Ce qui bloque** : chaque forme demande le fait de provenance qui manque —
l'arm de `release_of` pour le tuple, une preuve de propriété unique pour l'alias
et le slot de trait, et la preuve de cession pour un `CoroCreate` — et chacun va
dans le sens anti-conservateur s'il est faux : il libère un stockage que
l'appelant détient encore.

**Garde** : pas de marqueur `ALLOC_BALANCED`, car le slot du handle est minté et
rendu dans la staticlib que le compteur ne voit pas. Tests existants :
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/tests.rs::test_handover_thread_handle_result_is_walked_by_the_worker`
et
`crates/6-tools/axle_cli/tests/integration/launch_result_ir.rs::test_a_thread_handle_result_is_released_by_its_worker`.
Le résultat `string` est tenu par
`launch_result_ir.rs::test_a_thread_string_result_is_freed_by_its_worker`, sous
les deux échantillons `thread_result_string_is_released.axle` et
`thread_entry_forwarding_its_own_string_is_released_by_the_worker.axle`.

**Résidu assumé** : l'appel de libération est émis sans poll d'exception post-appel,
comme `dtor::emit`, car le shim `__release` est documenté comme ne levant jamais.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : `§165` (handle de tâche = `i64` nu).

## Sema, checks et diagnostics

### §340 — Deux classes génériques qui se nomment sur leur paramètre sont refusées 🟢

Quand `List<T>` nomme `ListIterator<T>` et que `ListIterator<T>` nomme `List<T>`,
celle qui est déclarée la première lit l'autre comme une réservation : sema refuse
avec E0001 (`class … is not generic`). Le refus est net, sans module invalide.

**Ce que ça empêche** : `list.iterator()` à la Java, qui rend un objet `Iterator<T>`
(`ArrayListIterator<T>` nommé depuis `ArrayList<T>`). Le protocole d'itération des
collections passe par un curseur entier (`nextSlot` / `elementAt`) à cause de cela.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/` (`synthesize.rs`, `instantiate/`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/generics.md` (« Limits / Uncabled »).

**Repro** :

```axle
class List<T> {
    items : T[];

    constructor(items : T[]) {
        self.items = items;
    }

    pub fn iterator(self) : ListIterator<T> {
        return new ListIterator<T>(self);
    }
}

class ListIterator<T> {
    list : List<T>;

    constructor(list : List<T>) {
        self.list = list;
    }
}

fn main() : i32 {
    return 0;
}
```

**Ce qui bloque** : l'instance abstraite de chaque classe ne peut être complétée qu'une
fois les deux classes abaissées, alors que sema la coupe à partir de membres qui ne le
sont pas encore.

**Garde** : `tests/samples/compile_fail/generics/mutual_generic_cycle.axle` (le repro
ci-dessus, attente E0001, le diagnostic que `generics.md` donne pour ce refus) ; après
correction il devient un `compile_pass` de sortie 0, suivi de `ArrayList.iterator()`
dans le stdlib.

**Sévérité** : 🟢 (surface refusée avec un diagnostic, aucune corruption).

**Dépendances** : bloque la forme `iterator()` de l'itération des collections.

### §281 — Un mot réservé est réservé partout, sans contexte grammatical 🟢

**Où** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`) ;
`crates/1-frontend/axle_lexer/src/token.rs` (les variantes `#[token(…)]`) ;
`crates/1-frontend/axle_parser/src/parser/tests.rs`
(`test_expect_identifier_accepts_contextual_keywords_with_lexer_spelling`, qui montre
que quelques mots sont déjà acceptés comme identifiants à des places précises).

**Docs** : `.claude/docs/language.md` (la surface) ; `docs/src/` (les pages qui nomment
les mots).

**Repro** : `of`, `type`, `drop` sont refusés comme identifiants dès le
lexer (`KEYWORDS`, chaque mot est un jeton propre, jamais `Identifier`), alors que la
grammaire ne réclame pas chacun à toutes ces places. `let of : i32 = 1;` est refusé au
parse (« expected an identifier, found `of` »).

**Ce qui bloque** : chaque retrait de `KEYWORDS` doit être justifié production par
production dans la grammaire : aucun retrait n'est sûr sans cette relecture. C'est un
changement de syntaxe visible (CONV-035 : `docs/` et CHANGELOG s'y rattachent).

**Garde** : un mot réservé qui n'apparaît dans aucune production de la grammaire qui le
refuse, à écrire.

**Sévérité** : 🟢 (qualité de la surface, aucune faute de compilation ni de mémoire).

**Dépendances** : `§252` (mot réservé partout, diagnostic muet).

## Conventions

### §342 — Un local déclaré avant un `try` quand le site est un `throw`, ou dans le `try` extérieur, fuit au-delà d'un `finally` 🟢

La liste que le rejeu de sortie de frame (`exit release`) exécute après les `finally`
ne vient que d'un site d'appel (`UnwindCleanups::withheld`) et ne couvre que les
locaux déclarés *avant* le `try` extérieur. Deux formes restent donc sans libération
quand l'exception quitte la frame :

- un local déclaré **avant** un `try … finally` dont le site qui lève est un `throw`
  (un `throw` n'est pas un appel : il ne porte aucune liste) ;
- un local déclaré dans le corps du `try` **extérieur** quand le site qui lève est dans
  un `try` **intérieur**.

Une allocation, un `await` et une `async fn` sont, eux aussi, des sites qui lèvent sans
porter la liste.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (`unwind/`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/exit_release.rs`.

**Docs** : `.claude/docs/codegen/lowering/exceptions.md` (« What a `finally` withholds »,
« When the release is owed »).

**Repro** : 1 000 itérations sous `axle build -O 0 --alloc-stats`, avec
`new i32[20000]` pour sortir de la pile ; la ligne « fuit » ne libère que les
exceptions.

```axle
fn leaveA() : i32 ! IOException {
    let mut buf : i32[] = new i32[20000];   // avant le try
    buf[0] = 1;
    try { throw IOException("boom"); } finally { print(""); }
    return buf[0];
}

fn leaveB() : i32 ! IOException {
    try {
        let mut buf : i32[] = new i32[20000];   // dans le try extérieur
        buf[0] = 1;
        try { throw IOException("boom"); } finally { print(""); }
    } finally { print(""); }
    return 0;
}
```

| Forme | allocs / frees |
|---|---|
| `leaveA` : local avant le `try`, site = `throw` | 2 000 / 1 000 (fuit) |
| `leaveB` : local dans le `try` extérieur, site dans un `try` intérieur | 2 000 / 1 000 (fuit) |
| `leaveA` dont le site est un **appel** (`boom();`) | 2 000 / 2 000 |
| local dans l'unique `try`, site = `throw` ou appel | 2 000 / 2 000 |

**Ce qui bloque** : seul un site d'appel porte `withheld`, et seuls les locaux définis
sur tous les chemins vers la queue de rethrow y sont listés.

**Garde** : à écrire — deux échantillons `compile_pass` à `ALLOC_BALANCED`, `leaveA` et
`leaveB` ci-dessus, lancés dans une boucle sous un `try`/`catch`.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

### §344 — Le récepteur fuit quand le résultat est une projection de lui 🟢

Un appel dont le résultat est un champ du récepteur transfère le champ sans libérer le
récepteur.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/`.

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`.

**Repro** : une méthode qui rend un de ses champs tableau (`return self.buf;`), appelée
sur un receveur que l'appelant n'utilise plus ensuite : le receveur n'est pas libéré
et le champ rendu survit à l'appel. Le sample qui l'épinglait a été retiré, car
le chemin « ranger un local puis le rendre » est refusé en amont (E0501).

**Ce qui bloque** : la passe ne distingue pas un résultat qui projette un champ du
récepteur d'un résultat indépendant ; libérer le récepteur libérerait le champ rendu.

**Garde** : à écrire — un sample du repro ci-dessus, sous `ALLOC_BALANCED`, dont l'attente
d'allocations équilibrées doit passer après correction ; à confirmer d'abord par
`axle check` que la forme est acceptée.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

### §345 — Les supertraits génériques n'ont pas d'arguments de type 🟢

Une arête de supertrait ne porte pas d'arguments de type, et un slot de contrat qui nomme
une classe générique sur le paramètre du trait n'est pas lié.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/traits/` (`edge_arity.rs`,
`trait_conformance.rs`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (« Limits »).

**Repro** : l'arête `extends` n'enregistre aucun argument, donc une implémentation
fausse passe `axle check` :

```axle
trait Source<T> { fn pull(self) : T; }
trait Named<T> : Source<T> { fn name(self) : i32; }
class S : Named<i32> {
    pub fn pull(self) : string { return "x"; }   // devrait être i32
    pub fn name(self) : i32 { return 2; }
}
fn main() : i32 { return 0; }
```

Le second défaut — un slot qui nomme une classe générique sur le paramètre du trait,
`trait Source<T> { fn items(self) : ArrayList<T>; }` — est refusé aujourd'hui par
E0014 (`Undefined type: T`) à la déclaration du trait.

**Ce qui bloque** : `edge_args_of` n'existe que pour les listes de traits d'une classe,
pas pour `extends`.

**Garde** : à écrire — un `compile_pass` du repro, et un `compile_fail` pour un argument
de supertrait de mauvaise arité.

**Sévérité** : 🟢 (surface refusée ou non liée, pas de corruption).

**Dépendances** : aucune.

### §346 — Lire la liaison d'un `for … of` après `set.remove(k)` est un use-after-free 🟡

`collections.md` documente le piège ; le compilateur ne le refuse pas.

**Où** : `crates/5-stdlib/axle_stdlib/` (collections) ; `crates/2-sema/axle_sema/`.

**Docs** : `.claude/docs/stdlib/collections.md`.

**Repro** :

```axle
fn main() : i32 {
    let set : HashSet<string> = new HashSet<string>();
    set.add("a");
    for k of set {
        set.remove(k);
        print(k);          // k est libérée par remove
    }
    return 0;
}
```

**Ce qui bloque** : la liaison n'est pas suivie comme un emprunt de l'élément du
conteneur ; un refus demande ce suivi.

**Garde** : à écrire — un `compile_fail` qui exige le refus, ou à défaut un `compile_pass`
sous `ALLOC_BALANCED` qui évite la lecture.

**Sévérité** : 🟡 (use-after-free).

**Dépendances** : aucune.

### §347 — `elementAt(slot)` est public et non validé sur les collections 🟡

`ArrayList.elementAt` contrôle la capacité, pas la longueur ; `HashSet` et `HashMap`
rendent une clé libérée sur un slot tombstone. `elementAtChecked(slot)` est la
lecture validée ; `elementAt` reste la lecture non gardée du protocole d'itération,
publique.

**Où** : `crates/5-stdlib/axle_stdlib/` (`ArrayList`, `HashSet`, `HashMap`).

**Docs** : `.claude/docs/stdlib/collections.md`.

**Repro** : `list.elementAt(list.capacity() - 1)` sur une liste plus courte lit un slot
non initialisé ; `set.elementAt(slot)` après `set.remove(k)` rend `k` libérée.

**Ce qui bloque** : le protocole d'itération passe par un curseur entier public ; le
rendre privé retire la surface au code utilisateur.

**Garde** : `element_at_checked_refuses_a_dead_slot.axle` tient la voie validée ;
reste à refuser (ou rendre privée) la lecture non gardée.

**Sévérité** : 🟡 (lecture hors bornes, clé libérée).

**Dépendances** : `§346`.

### §351 — Un nom d'instance est une chaîne que le résolveur doit relire 🟢

Une occurrence imbriquée (`Shared<Model<i32>>`, `Model<i32>[]`) est réécrite en nom
d'instance par `instantiate_nested_generics`, puis `ResolveCtx::resolve` cherche ce nom dans la
table de noms de la crate. La fragilité est cet aller-retour par une chaîne : tout fait
mémoïsé pour le programme entier dont la projection par crate n'est inscrite que sur le
chemin de création rouvre le défaut, et il apparaît comme un E0014 sur un type bien écrit.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/types/mod.rs` (`instantiate_nested_generics`,
`named_instance`), `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` (`cached_instance`,
`remember_instance`), `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/build.rs`,
`crates/2-sema/axle_sema/src/hir_builder/tables/names.rs` (`bind_instance_name`).

**Docs** : `.claude/docs/sema/lowering/stdlib-class-synthesis.md` (« Generic instantiation »).

**Repro** : la matrice de `crates/2-sema/axle_sema/src/tests/workspace.rs` (forme × forme d'imbrication × dépendance directe,
transitive ou stdlib).

**Ce qui bloque** : la bonne conception porte le `HirType` résolu à travers
`instantiate_nested_generics` au lieu de le réécrire en nom ; le cache et la table de noms
sont aujourd'hui tenus ensemble par une seule porte (`cached_instance` / `remember_instance`)
et un échec bruyant (E0001), pas supprimés.

**Garde** : `test_named_instance_unregistered_name_reports_internal_error` et la matrice.

**Sévérité** : 🟢 (aucun programme valide n'est refusé aujourd'hui).

### §354 — Un défaut de trait d'une dépendance est refusé tant que son corps nomme autre chose que `self`, ses paramètres et leurs membres 🟡

Le défaut d'un trait déclaré par une crate dépendante est greffé sur l'implémenteur
de la crate qui dépend, mais son corps est abaissé dans l'espace de noms de cette
dernière : seul un corps de littéraux, de `self`, de paramètres et de membres
atteints par eux est porté (`BodyShape`). Tout autre corps (appel d'une fonction libre
de la crate du trait, type écrit par nom, `let`, boucle `for`) et tout trait générique
sont refusés par E0026 `trait_default_not_carried`. Deux autres formes restent sans
greffe : une instance de classe générique qui omet un défaut (jugée par son gabarit, sa
rangée de dispatch reste courte), et une classe écrite avant le `use` qui importe le
trait (la passe 1 marche dans l'ordre source ; E0026 `trait_default_unavailable`).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default_carry.rs`,
`.../type_def/trait_source.rs`,
`crates/2-sema/axle_sema/src/hir_checks/traits/trait_conformance.rs`.

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (Limits).

**Repro** : une dépendance `pub trait W { fn m(self) : i32; fn f(self) : i32 { return helper(); } }`
avec `pub fn helper() : i32 { return 3; }`, et un `class C : W { pub fn
m(self) : i32 { return 1; } }` dans
l'application : E0026 sur `C`.

**Ce qui bloque** : abaisser le corps dans l'espace de noms de la crate qui déclare le trait.
La vue locale de `IdTable` est vidée entre deux crates (`clear_crate_view`) et n'a aucune
porte pour la mettre de côté puis la rétablir le temps d'un corps ; sans elle, un nom du
corps se lit dans la mauvaise crate (capture), d'où le refus plutôt que l'abaissement.

**Garde** : `test_dependency_default_naming_a_free_function_is_refused_not_dropped` et
`test_generic_dependency_trait_default_is_refused_with_its_reason`
(`crates/2-sema/axle_sema/src/tests/workspace_traits.rs`).

**Sévérité** : 🟡 (un défaut riche d'une bibliothèque doit être réécrit dans l'implémenteur).

---

### §465 — Un callee qui `match` un enum emprunté fait retenir la libération du caller, même s'il ne rend rien 🟡

La marche de rétention traite un callee qui `match` un paramètre d'enum comme
s'il en prenait une part : le caller retient alors la libération de son enum.
Quand le callee ne rend jamais le payload (il rend un objet frais, ou rien),
le payload de l'enum n'est libéré par personne — la retenue protège d'un
double free qui n'existe pas dans cette forme.

**Où** : `crates/2-sema/axle_hir_facts/src/ownership/param/store_away.rs` (la marche de rétention, `note_arm_value_transfer`), `returns_fresh.rs` (`path_storage`, `match_storage`).

**Repro** : `fn peek(s : Slot) : i32 { return match s { Slot::Full(g) => g.cell as i32, Slot::Empty => 0 }; }` appelé sur un enum local — le payload du local n'est libéré ni par le callee ni par l'appelant.

**Ce qui bloque** : distinguer « le callee rend le payload » (transfert, retenir est juste) de « le callee ne fait que le lire » — le fait est déjà dans `path_storage` (`SoleOwner` contre `FreshAlloc`), il faut le lire au lieu de retenir par défaut.
**Garde** : un sample `ALLOC_BALANCED` de la forme lue-seulement, compteur de drop à 1.
**Sévérité** : 🟡 (fuite sur un chemin correct).

## Codegen — caches, IR et émission

### §469 — Le cache de spill d'argument tableau survit aux écritures d'élément, de champ et de local 🟢

Le spill d'un argument tableau calculé est clé sur `HirNodeId` et réutilisé par
la seconde occurrence du même nœud dans un bloc. Il est vidé à la rotation de
bloc et par `invalidate_loads_through_buffer` (les idiomes `memset` / `memcpy`),
mais **pas** par les autres portes qui vident les caches de valeur
(`invalidate_all_gep_values`, `invalidate_field_loads`, `invalidate_local_load`).
Si un transform duplique un sous-arbre sans `HirNodeId` neuf et qu'une écriture
d'élément, de champ ou de local s'intercale, la seconde occurrence relit la
copie de la première.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cache/cache_api.rs`,
`cache_api_addresses.rs`, `expr/args.rs` (le spill).

**Repro** : non reproduite — il faut un transform qui re-matérialise un argument
tableau calculé dans le même bloc sans id neuf, avec une écriture entre les deux.

**Ce qui bloque** : nommer ce transform. Vider le spill dans les trois autres
portes est sans risque pour la correction mais change des comptes d'instructions
que le plancher d'IR fige.

**Garde** : à écrire avec le repro.

**Sévérité** : 🟢 (miscompile dans une fenêtre étroite ; non confirmée).

### §529 — Un lien refusé par LLD termine `axle` sans message 🟡

Quand l'exécutable de sortie est tenu ouvert par un processus (le programme compilé par un
build précédent, encore lancé), `axle build` s'arrête avec le code 1 et n'affiche rien :
ni `error[CODEGEN]`, ni la ligne de LLD. Le CLI refuse désormais ce cas avant de compiler
(`commands/output_path.rs`) ; l'échec du lien lui-même, lui, reste muet.

> **À reconfirmer :** la cause. Aucun `eprintln!` du chemin d'erreur du CLI n'est atteint
> (`consume_codegen` ne voit pas d'`Err`), ce qui laisse supposer que LLD termine le
> processus au lieu de rendre son code. `axle_lld_link_coff` compte sur `lldMain` pour
> convertir une erreur fatale en code de retour ; la page de LLD sur `exitLld` n'a pas
> été relue pour la version embarquée.

**Repro** (Windows) : tenir ouvert le fichier de sortie avec un handle sans partage, puis
`axle build hello.axle -o <ce fichier>` ; sortie : `Building … → …`, code 1, rien d'autre.

**Où** : `crates/3-codegen/axle_codegen_kernel/lld_shim.cpp` (`axle_lld_link_coff`),
`crates/3-codegen/axle_codegen/src/binary/linker.rs` (`failed_link`).

**Docs** : `.claude/docs/codegen/` (émission binaire et lien en processus).

**Ce qui bloque** : confirmer où le processus se termine ; si c'est LLD, le shim doit
installer ce qui fait revenir `exitLld` au lieu de quitter.

**Garde** : un test d'intégration qui lie vers un fichier tenu ouvert et exige un message
non vide et un code non nul.

**Sévérité** : 🟡.


## Stdlib, runtime et surface

## #glm — audit GLM (2026-11-01)

*Passe d'audit menée en dehors des campagnes précédentes. Les entrées dont le
mécanisme a été **vérifié** — code relu et, quand il se reproduit, repro rejoué
sur `target/release/axle.exe` — ont été promues dans le corps du fichier, à leur
famille, en gardant leur `§`. Restent ici celles dont le mécanisme n'a pas été
rejoué.*

## #glm — audit GLM, passe 2 (2026-11-01)

*Même convention : les entrées vérifiées depuis ont rejoint le corps du fichier
et gardent leur `§` ; restent ici les findings dont le mécanisme n'a pas été
rejoué.*

### §414 — TLS : tous les échecs indistinguables, timeout négatif non spécifié 🟢

Un certificat invalide, un timeout de handshake, un reset réseau et un handle
inconnu répondent tous `TLS_ERROR = -1`, la seule distinction étant le texte
de `tlsLastError()` (256 octets, tronqué) — distinguer « certificat expiré »
(non retryable) de « timeout » (retryable) impose de parser un message en
anglais. Par ailleurs un `timeoutMillis` négatif est traité comme « 0 = attente
infinie » sans être documenté.

**Où** : `crates/5-stdlib/axle_tls/src/lib.rs` (les retours `TLS_ERROR`), `axle_tls/src/stream.rs` (`timeout_millis > 0`), surface `axle/net/tls.axle`.

**Docs** : `.claude/docs/stdlib/net.md`.

**Ce qui bloque** : la classification d'erreur demande une énumération de
retour nouvelle (un second canal : code structuré + message), donc un
changement d'ABI du shim — à arbitrer comme §0.0.

**Garde** : un test du shim qui distingue au moins « certificat » de
« timeout » sans lire le message.

**Sévérité** : 🟢 (diagnostic dégradé, timeout non documenté).

**Dépendances** : le même shim, autre code de retour.

### §417 — `#[axle_native]` : aucun filet panic → exception devant l'ABI C 🟢

Le proc-macro fait exactement `#[no_mangle] pub extern "C" #sig #block` : aucun
`catch_unwind`, aucune conversion panic → `AxleException`. Tout `unwrap`,
index hors bornes ou arithmétique checked qui paniquerait dans l'un des ~150
shims avorte le processus au lieu de lever l'exception déclarée. La doc
d'exit de `channels.rs` promet « never a panic » sans filet qui l'exige ;
aucun panic atteignable n'a été trouvé dans les shims visités, mais rien
n'empêche d'en introduire un à la prochaine PR — le macro est l'endroit où un
filet coûte zéro appelant.

**Où** : `crates/5-stdlib/axle_stdlib_macros/src/lib.rs` (l'expansion du macro).

**Docs** : `.claude/docs/stdlib/surface-convention.md`.

**Ce qui bloque** : un `catch_unwind` au macro demande de décider du code
d'exception représentant « défaut interne du shim » (une classe dédiée ou
l'exception générique) et de son coût sur les chemins chauds — c'est un choix
de surface, pas un correctif local.

**Garde** : un test du macro : un shim qui panique lève l'exception dédiée au
lieu d'avorter.

**Sévérité** : 🟢 (durcissement — classe ouverte, aucun panic vivant trouvé).

**Dépendances** : §418 (l'autre garde manquante de la même frontière).

## #glm — audit GLM, passe 3 (2026-11-01)

*Les probes ouverts par la passe 2 sont tranchés ici : le probe 1 est le poll
absent d'un natif sans `!`
(corrigé depuis), le probe 2 est clos sans finding (la promesse de couverture de
`HandleOrigins::minters` est tenue — les formes Index/TupleInit/Ternary/Match
sont parcourues à toute profondeur), les probes 3 et 4 sont le double free du
binder (corrigé depuis) et le cast `Nullable as ptr`.
Ces trois-là, rejoués, ont rejoint le corps du fichier ; restent ici les deux
findings d'overload et le reste de la passe.*

## #glm — audit GLM, passe 4 (2026-11-01)

*Quatre agents en fins-fonds : async_lowering + auto_vectorize lus intégralement,
les idioms géants, les fins-fonds codegen jamais balayées, et le contrat
sema↔codegen à l'échelle des 18 faits estampés (la table vit en §457 dans
`reference.md`). Les probes de la passe 3 sont fermés : le double-free candidat
du break-à-travers-deux-try est falsifié (cycle `caught_exception_owners`
propre), le champ vectoriel de classe est capé par `claimable_align`,
la réassociation entière des réductions est exacte (langage
wrapping).*

### §433 — L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib 🟡

Le champ `unwind_cleanups` est porté sur le nœud précisément parce qu'une table
clé par id ne survit pas à la monomorphisation — le doc de `CallEffect`
l'énonce comme une fuite de tous les locaux possédés du frame. Mais le portage
sur le nœud ne survit pas à la frontière métadonnées : `CallSiteFacts` est
`#[serde(skip)]`, donc le corps exporté du build stdlib perd les snapshots.
Dans le programme utilisateur, `drop_insertion` fait `if f.carried_body
{ continue; }` et aucun autre écrivain de `set_node_unwind_cleanups` n'existe.
Le lecteur — l'arête d'unwind de codegen (`effect.unwind_replay()`) — lit donc
`NOTHING_TO_REPLAY` sur chaque appel levant d'une méthode instanciée de
`HashMap` / `ArrayList` / `HashSet` : les locaux possédés du frame de
l'instance fuient sur le chemin levant. C'est la fuite exacte que la conception
du champ était censée rendre impossible.

**Où** : `crates/0-base/axle_hir/src/expr/call_effect.rs` (le `#[serde(skip)]`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/driver.rs` (`carried_body` refusé), `crates/5-stdlib/axle_stdlib/build_modules/metadata.rs` (l'export).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`,
`.claude/docs/codegen/lowering/exceptions.md`.

**Repro** : une méthode générique stdlib dont un appel intérieur est un site
levant avec un local possédé au point de l'appel (un temp string vivant à
travers un appel qui lève, ou une faute de bornes traitée comme site levant par
`axle_hir_facts::cfg::unwind`), instanciée, appelée dans un `try` — sous
`--alloc-stats` en boucle, le chemin levant fuit.

**Ce qui bloque** : soit retirer le `skip` sur `unwind_cleanups` (les
statements se sérialisent déjà — les drops du chemin normal voyagent, eux),
soit faire re-stamper `unwind_stamp` sur les `carried_body` (le snapshot est
fonction du corps, déjà final dans l'instance). La visibilité runtime dépend
d'un site levant à locaux possédés dans un corps porté — probable via les
fautes de bornes, à confirmer par exécution.

**Garde** : un test « instance d'une classe générique, appel levant dans la
méthode, local possédé au site » comparant le replay de l'original et de
l'instance.

**Sévérité** : 🟡 (fuite sur le chemin levant, jamais une libération fautive).

**Dépendances** : §342 (la même liste, autre fenêtre).

### §435 — Un launch refusé laisse les raises co-owned orphelins et le bloc d'args fui 🟡

`spawn_expr` évalue les args, incrémente le refcount de chaque argument
co-owned (`handover::raise_co_owned`), alloue le bloc d'args, puis lance. Côté
runtime, les quatre chemins de refus de la porte Task font `refusal::raise(...)`
puis `return 0` **sans** compenser les incréments ni toucher le bloc : le
worker qui exécuterait `release_handed` ne tournera jamais. Chaque argument
`Shared<T>` co-owned gagne un +1 permanent, le bloc d'args est fui. La porte
OS-thread documente la fuite du bloc comme choix délibéré (« a leak is the safe
direction ») — la porte Task et la moitié refcount ne portent aucun commentaire
de ce genre. Le poll post-launch ne rejoue que les cleanups sema des locaux
HIR : le raise et l'alloc codegen-side sont invisibles de sema.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/spawn.rs` (`raise_co_owned`, `pack_args`, l'ordre avant le launch), `crates/4-runtime/axle_runtime/src/concurrency/carrier/spawn.rs` (les quatre refus), `spawn_door.rs`.

**Docs** : `.claude/docs/concurrency/thread-world.md`,
`.claude/docs/codegen/lowering/concurrency.md`.

**Repro** : sous pression de pool (ou plateforme refusant le fault handler) : `try { spawn worker(sharedObj); } catch (e : IllegalStateException) { }` en boucle — fuite monotone de l'objet et du bloc.

**Ce qui bloque** : réordonner raise/pack autour d'un launch réussi (le refus
ne laisse alors rien à libérer), ou documenter le contrat de fuite dans
`spawn_door.rs` comme la porte OS-thread le fait.

**Garde** : un test runtime — mocker le refus, spawn avec un arg `Shared`,
compter les libérations.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : §174 (l'autre moitié de la famille « chemin d'erreur du
launch »), §280.

## Preuves et contexte

*Relevé du 2026-10-24, sur `target/debug/axle.exe` reconstruit après la refonte de
sema et de codegen. Une entrée ci-dessus n'est ouverte que si une ligne de ce tableau
la confirme ; un chemin cité plus haut a été remis à jour contre l'arbre.*

### Verdict par entrée

| id | Verdict | Preuve |
|---|---|---|
| `§280` | ouvert, copie déclarée corrigée | `let g = spawn work(); let h = g;` émet désormais un `cancel_future_handle` sur le propriétaire (`Flow::rebind`, `Flow::revive_release`, `walk/alias.rs` ; gardes `test_abandoned_handle_copy_*` dans `handles/abandoned.rs`). Restent ouverts : l'affectation `h = g;` (durées de vie non ordonnées) et `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; await fs[0];`, qui n'émet aucun cancel pour `fs[1]` — la libération est indexée par `LocalId`, donc pas d'élément. |
| `§108` | ouvert | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `collect_handle_index_escapes` (`program/collectors.rs:86`) ; garde `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` présente. |
| `§0.0` | ouvert | `ResultDrop` ne porte que `None`, `String`, `Shared`, `Owned` (`coro/types.rs:40-52`), et sa doc dit qu'un tableau ne libère rien ; `SlotDrop::from_abi` décode `ASYNC_DROP_ARRAY` pour un champ de frame seulement. |
| `§174` | ouvert | `launch_result/proofs.rs`, `handover/fate.rs::thread_result_walk` (l. 93) présents ; les trois tests cités existent (`handover/tests.rs`, `launch_result_ir.rs` ×2) ; les deux échantillons de résultat `string` existent sous `tests/samples/compile_pass/memory/`. |
| `§340` | ouvert | `axle check` sur le repro : `E0001 class ListIterator is not generic`. Garde `compile_fail/generics/mutual_generic_cycle.axle` ajoutée. |
| `§281` | ouvert | `KEYWORDS` contient `type`, `drop`, `malloc`, `free` (`keywords.rs:31,61,63,64`) et `of` (l. 87) ; `let of : i32 = 1;` : « expected an identifier, found `of` ». |
| `§342` | ouvert, repro corrigé | Le repro d'origine (`throw new IOException`) ne compile plus (`new` redondant en position de `throw`) et sa forme (local dans l'unique `try`) ne fuit pas. Les deux formes qui fuient sont mesurées ci-dessous. |
| `§344` | ouvert, non rejoué | La passe n'a pas de notion de résultat-projection (`own_arg_temps.rs` : un champ lu « nomme un stockage que son conteneur possède », test `test_owes_release_refuses_a_field_projection`). Mon essai (`take()` suivi de `drop b`) double-libère parce que `h` libère déjà le tampon : il ne reproduit pas la fuite du receveur. |
| `§345` | ouvert, repro remplacé | `trait Named<T> : Source<T>` avec `pull(self) : string` pour `Named<i32>` : `✓ Check successful`. Le slot `ArrayList<T>` dans un trait est refusé par E0014 à la déclaration. |
| `§346` | ouvert | `for (k of set) { set.remove(k); print(k); }` : `✓ Check successful`, avec ou sans parenthèses. `collections.md:212` le dit : « Not refused ». |
| `§347` | ouvert | `elementAt` reste non gardé (`ArrayList` borné par la capacité, `HashSet` / `HashMap` sans lecture de l'octet de contrôle) ; `elementAtChecked` est la voie validée. |
| `§351` | ouvert | `instantiate_nested_generics` → `named_instance(ctx, pretty: String, …)` (`types/mod.rs:163,205`) ; le test `test_named_instance_unregistered_name_reports_internal_error` existe (`types/tests.rs:92`). |
| `§354` | ouvert | `trait_default_not_carried` (`error/msg/oop.rs:111`, raisons `carry_reason::*`) ; `trait_default_carry.rs` ; les deux tests cités existent (`src/tests/workspace_traits.rs`). |

### Repros rejoués

Programmes dans `/tmp/ledger/`, `axle build -O 0 --alloc-stats`, 1 000 itérations sauf
mention.

| Entrée | Programme | allocs / frees |
|---|---|---|
| `§342` | `leaveA` : local avant le `try`, site = `throw` | 2 000 / **1 000** |
| `§342` | `leaveB` : local dans le `try` extérieur, site dans un `try` intérieur | 2 000 / **1 000** |
| `§342` | témoins : site = appel ; local dans l'unique `try` | 2 000 / 2 000 |

### Contexte des déplacements

La passe `drop_insertion` est rangée par responsabilité (`program/`, `ledger/`,
`bindings/`, `walk/`, `reclaim/`, `fields/`, `handles/`, `elements/`, `unwind/`). Les
chemins que cette page a cités avant le 2026-10-24 se lisent ainsi :

| Ancien chemin (`drop_insertion/…`) | Chemin actuel |
|---|---|
| `future_handle.rs` | `handles/abandoned.rs` |
| `collectors.rs`, `owned_object.rs` | `program/collectors.rs`, `program/owned_object.rs` |
| `release.rs` | `ledger/release.rs` |
| `own_params.rs` | `bindings/own_params.rs` |
| `handle_decl.rs` | `walk/decl.rs` |
| `elem_ownership.rs`, `fresh_arrays.rs` | `elements/elem_ownership.rs`, `elements/fresh_arrays.rs` |
| `field_store.rs`, `field_plan.rs` | `fields/field_store.rs`, `fields/field_plan.rs` |

Les tests de workspace de sema vivent sous `crates/2-sema/axle_sema/src/tests/`
(`workspace.rs`, `workspace_traits.rs`), pas sous un `tests/` à la racine.

### §515 — Un type valeur ne se partage pas : `share a` sur un struct est la porte voulue, et elle ne marche pas

`share a`, `share P { … }` et `Shared<P>` sur un struct, un enum, un enum à payload ou un nullable
de struct sont acceptés par `axle check`, puis `axle build` échoue : `Internal codegen error:
Shared::wrap source: expected a pointer SSA value, got %T.P = type { i32, i32 } — sema invariant
violated`. Le codegen suppose une classe (un pointeur d'objet) ; un struct est un agrégat en ligne.
Une erreur interne atteint l'utilisateur, ce que la règle « les erreurs sont des données »
interdit, et `axle check` ne la voit qu'avec `--deep`.

C'est aussi **le seul moyen prévu** de partager un struct : un struct n'a qu'un propriétaire
(`§507`), et `share a` est la porte vers plusieurs.

**Décision** :
1. **Tout de suite**, sema refuse `share` et `Shared<V>` sur un type valeur avec une erreur dédiée
   (c'est la partie fermée par les commits de synchronisation de `check` et `build`).
2. **Ensuite**, on l'implémente : `share a` déplace le struct dans un bloc partagé (en-tête de
   refcount + les octets en ligne), sans copie ; `s.x` lit et écrit à travers le handle ; à zéro,
   le destructeur synthétisé du struct tourne sur l'adresse du payload (`StackDtor` existe déjà),
   puis le bloc est libéré. Comme une classe, le payload n'est pas synchronisé : c'est
   `synchronized` qui protège.

**Ce qui reste ouvert** : `unshare` rend `S | null`, et un struct qui possède une ressource ne peut
pas être nullable (`E0001`, voir `types.md`) : sa forme de retour est à décider.

**Repro** :
```axle
struct P { x : i32; y : i32; }
fn main() : i32 {
    let s = share P { x: 1, y: 2 };
    return s.x;
}
```
`axle check` réussit, `axle build` → erreur interne de codegen (jusqu'au refus).

**Garde** : un `compile_fail` par genre de type valeur tant que le refus est la réponse ; ensuite un
`compile_pass` qui partage un struct, écrit par un handle et lit par l'autre.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/` (`Shared::wrap`, `ShareOwned`),
`crates/2-sema/axle_sema/src/hir_builder/expr/mem/` (le verbe `share`).
**Taille** : S pour le refus, M pour l'implémentation. **Sévérité** : 🟡.
**Dépendances** : §507.
