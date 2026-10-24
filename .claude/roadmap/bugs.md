# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

Les entrées sont rangées par famille de défaut ; dans chaque famille, les 🟡 précèdent les 🟢. Les numéros `§N` sont stables et ne se renumérotent jamais.
Une entrée reste ouverte tant que son blocage décrit ci-dessous n'est pas levé ; celle qui est fixée en code se supprime.

| id | Titre | Sévérité | Zone |
|---|---|---|---|
| `§280` | Abandon d'un handle de tâche : une copie `let h = g;` et un `Future<T>[]` drainé en partie fuient | 🟡 | sema · handle_flow |
| `§363` | Une valeur `dyn Trait` qui possède une classe n'est jamais libérée (local, retour, `own`, élément) ; seul le champ est refusé (E0709) | 🟡 | sema · drop_insertion / traits |
| `§364` | Écraser une case d'un tableau d'objets possédés ne libère pas l'ancienne valeur, et un littéral `[new T(), …]` ne libère jamais ses éléments | 🟡 | sema · drop_insertion · elem_ownership |
| `§108` | Handle dont l'index sort en `i64` garde sa place de registre | 🟢 | sema · drop_insertion / stdlib net |
| `§0.0` | `AsyncDropKind::of_value` rend `None` pour un tableau : résultat écarté sans libération | 🟢 | sema · launch_result / async_drop |
| `§174` | Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) | 🟡 | sema · launch_result |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | 🟢 | sema · instanciation |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | 🟢 | front-end · lexer |
| `§341` | Dette que les règles CONV-041 et 043 exposent | 🟢 | conventions |
| `§342` | Un local déclaré avant un `try` quand le site est un `throw`, ou dans le `try` extérieur, fuit au-delà d'un `finally` | 🟢 | sema · drop_insertion |
| `§343` | Tâche annulée en pleine activation : frames et blocs de liste en cache non libérés | 🟢 | runtime · switch |
| `§344` | Le récepteur fuit quand le résultat en est une projection | 🟢 | sema · drop_insertion |
| `§345` | Supertraits génériques sans arguments de type ; slot de contrat sur une classe générique non lié | 🟢 | sema · traits |
| `§346` | Liaison de `for … of` lue après `set.remove(k)` : use-after-free non refusé | 🟡 | sema · stdlib |
| `§347` | `elementAt(slot)` public et non validé sur les collections | 🟡 | stdlib · collections |
| `§348` | La copie d'une vue de message rendue par une fonction n'a pas de propriétaire | 🟢 | sema · string_acquire |
| `§349` | Vue du message d'une exception non copiée au handler (cinq formes) | 🟡 | sema · string_acquire |
| `§351` | Un nom d'instance est une chaîne que le résolveur doit relire | 🟢 | sema · generics |
| `§353` | Les quatre synthétiseurs de types de la stdlib n'ont pas la même déduplication par programme | 🟢 | sema · stdlib_class |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | 🟡 | sema · traits |

## Fuites et libérations de mémoire

### §280 — Un handle de tâche abandonné fuit quand il est copié ou quand il vit dans un `Future<T>[]` drainé en partie 🟡

La libération d'un handle de tâche abandonné lit `Unread::EveryPath`, le dual de
l'ensemble d'E0769, joint par **intersection** : un refus peut reposer sur un chemin
qui abandonne un emprunt, une libération non, puisqu'elle est émise à *chaque* sortie
de portée.

Deux formes restent en fuite, chacune pour ne pas libérer sous un propriétaire
survivant :

- une copie (`let h = g;`) : `settle` solde les deux noms, donc aucun n'est libéré ;
- un `Future<T>[]` drainé en partie : les tableaux sont hors de l'ensemble.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/flow.rs`
(`Flow::settle`, `Flow::unread`), `…/handle_flow/mod.rs` (enum `Unread`,
`handles_unread_at_exit`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handles/abandoned.rs`
(`abandoned_future_handles`).

**Docs** : `.claude/docs/concurrency/handle-space.md` (« An abandoned task reads as
consumed »), `.claude/docs/sema/transforms/drop-insertion.md` (« Off-ledger releases »).

**Repro** : `let g = spawn work(); let h = g;` puis aucune lecture de `g` ni de `h` :
la tâche est abandonnée sans annulation, parce que la copie solde les deux noms.

**Ce qui bloque** : l'analyse ne sait pas qu'une copie est un alias du même handle, ni
suivre un élément de tableau. Un cancel émis là où un autre nom lit encore le handle
libère une ligne qu'il tient (double libération), donc il faut un alias exact avant
d'émettre.

**Garde** : un test HIR qui épingle l'absence d'annulation sur la copie abandonnée,
à écrire ; après correction, il doit lire une annulation.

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
(`collect_handle_index_escapes`) ; `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/ledger/release.rs`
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

**Repro** : un `Future<i32[]>` issu d'une `async fn` qui rend un `T[]` (`malloc<T>(n)`),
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

### §363 — Une valeur `dyn Trait` qui possède une classe n'est jamais libérée ; seul le champ est refusé 🟡

Une classe rangée derrière un type de trait (`dyn Widget`, `dyn Cell`) perd son
propriétaire à l'abaissement : le cleanup de portée ne voit qu'un pointeur opaque, pas
un `HeapOwned<T>`. Le compilateur le sait pour un **champ** (E0709, « a class stored in
a trait-typed field is not fully lowered yet »), mais les autres positions du même
défaut compilent en silence et fuient.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/owned_object.rs`
(`is_drop_owned_object` / `drop_owned_object_nullable` ne reconnaissent que
`HirType::HeapOwned(_)`, jamais un `User(trait)`), `…/drop_insertion/bindings/own_params.rs`
(un paramètre `own` de type trait n'est pas enregistré), `…/drop_insertion/walk/decl.rs`,
`crates/2-sema/axle_sema/src/hir_checks/traits/trait_field_gate.rs` (le seul garde, limité
aux champs), `type_def::lower_field` (le qualificatif `own` / `shared` est abandonné).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« ByType »),
`.claude/docs/errors/codes/` (E0709).

**Repro** : mesuré avec `axle build -O n --alloc-stats`, 100 000 itérations. Le `HIR`
(`--emit hir`) montre la différence à l'œil : la classe concrète reçoit
`drop_owned[dtor=class#N](local)`, le `dyn Cell` n'en reçoit aucun.

```axle
trait Cell { fn size(self) : i32; }
class Big : Cell {
    pad : i64[];
    constructor() { self.pad = malloc<i64>(512 as i64); }
    pub fn size(self) : i32 { return 512; }
}
class Maker {
    pub fn make(self, k : i32) : dyn Cell ! IllegalStateException {
        if (k > 1000000) { throw IllegalStateException("never"); }
        return new Big();
    }
    pub fn makeC(self, k : i32) : Big ! IllegalStateException {
        if (k > 1000000) { throw IllegalStateException("never"); }
        return new Big();
    }
}

fn runM2(m : Maker, n : i32) : i32 ! IllegalStateException { let mut t : i32 = 0; for (f of 0..n) { let c : dyn Cell = m.make(f); t = t + c.size(); } return t; }
fn runN2(m : Maker, n : i32) : i32 ! IllegalStateException { let mut t : i32 = 0; for (f of 0..n) { let c : Big = m.makeC(f); t = t + c.size(); } return t; }
```

| Forme (allocs / frees) | `-O0` | `-O1` | `-O2` | `-O3` |
|---|---|---|---|---|
| `runN2` — la classe concrète lâchée par l'appelant | 200 001 / 200 001 | idem | idem | idem |
| `runM2` — le `dyn Cell` lâché par l'appelant | 200 001 / 1 | 200 001 / 1 | 1 / 1 | 1 / 1 |
| `runM1` — `let c : dyn Cell = new Big();` en place | 200 001 / 1 | 200 001 / 1 | 1 / 1 | 1 / 1 |
| `fn dispose(own c : dyn Cell) {}` appelé sur chaque valeur | rien n'est libéré | | | |
| un champ `one : dyn Cell` ou `Shared<Cell>` | refusé, E0709 | | | |

Lecture : à `-O2` et au-delà c'est **LLVM** qui supprime la paire `malloc` / ctor d'un objet
dont le pointeur ne s'échappe pas, ce qui masque la fuite des formes purement locales ; ce n'est
pas une libération du compilateur (`--emit llvm-raw` n'en contient aucune). Dès que l'objet
s'échappe (rangé dans un champ, un tableau, rendu), la fuite reste à tous les niveaux : voir
§364, et le cas réel ci-dessous. Piège pour qui mesure : un bench `-O3` d'une forme locale
conclut à tort que tout va bien.

Le HIR de `runM1` / `runM2` laisse `let c : Cell = new Big();` sans `stack` ni `drop_owned`, là où
celui de la classe concrète reçoit `drop_owned[dtor=class#N]` : un local de type trait n'est pas
classé comme objet possédé (`is_drop_owned_object`), donc rien n'est émis en fin de portée.
Reste à établir si `escape_promote` le refuse aussi (le journal `--emit decisions` n'attribue pas
ses refus à un binding nommé).

Cas réel : le toolkit `zaffre` demande ses cellules à `DataSource::cell(row, col) : dyn Widget`
à chaque layout (un layout suit chaque survol, clic ou cran de molette) : la page Audit de la
galerie perdait ~140 Ko par layout, soit 464 Mo sur 3 000 layouts. Tout l'arbre de widgets est
construit en `dyn Widget`, donc rien de ce qui est reconstruit n'est jamais rendu.

**Ce qui bloque** : un `dyn Trait` est « un pointeur d'objet dispatché sur `__type_id` », sans
type concret statique pour décider du destructeur. Il faut une libération par dispatch :
un slot de destruction (`__dtor` puis `free`) dans la table de dispatch du trait, que
`DropOwnedObject` appelle quand le binding est de type trait. Le piège à écarter est la
double libération : un `dyn` lu dans un tableau ou un champ est un second nom, jamais un
second propriétaire (voir `elem_ownership.rs`). Le garde-fou E0709 doit s'étendre en
attendant : refuser (ou avertir) un `dyn` possédé qui sort d'une fonction, un paramètre `own`
de type trait et un `malloc<dyn T>`, au lieu de ne refuser que le champ.

**Garde** : à écrire — `runM` / `runN` ci-dessus sous `ALLOC_BALANCED` ; `runM` doit passer
après correction. Aucun sample existant ne l'épingle
(`compile_pass/oop/primitive_to_trait_value_escaping.axle` ne couvre que la boîte d'une
valeur primitive).

**Sévérité** : 🟡 (fuite, jamais une libération fautive ; mais sans diagnostic, sur la forme
la plus naturelle d'une interface graphique).

**Dépendances** : §364 ; le cas du champ est la même cause (E0709).

### §364 — Écraser une case d'un tableau d'objets possédés ne libère pas l'ancienne valeur ; un littéral n'en libère jamais les éléments 🟡

La libération des éléments d'un tableau d'objets est un parcours au **démontage** du tableau
(`ArrayElementCleanup::DtorThenFree`), accordé seulement aux locaux dont chaque apparition est
dans l'allow-list de `elem_ownership.rs`. Ce qu'une affectation d'élément remplace n'est jamais
rendu, et un tableau stocké dans un champ n'a pas de parcours du tout.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/elem_ownership.rs`
(« Conservative towards leaking »), `…/drop_insertion/fields/field_store.rs`, `…/fields/field_plan.rs`
(le destructeur synthétisé d'une classe libère le tampon d'un champ tableau, pas ses éléments),
`…/drop_insertion/elements/fresh_arrays.rs` (le littéral `[new T(), …]`).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« Buffer », « DropArray »).

**Repro** : 100 000 itérations, `--alloc-stats`, `-O0`/`-O2` ; `Big` est la classe de §363
(2 allocations par instance : l'objet et son tampon `pad`) :

| Forme | allocs / frees |
|---|---|
| champ `one : Big`, `self.one = new Big()` répété | 200 003 / 200 003 (correct) |
| champ `cells : Big[]` (`malloc<Big>(8)`), `cells[i] = new Big()` répété | 1 600 018 / 18 |
| champ `cells : dyn Cell[]`, même chose | 3 200 001 / 1 |
| champ `cells : Shared<Big>[]`, `cells[i] = new shared Big()` répété | 800 010 / 10 |
| champ `cells : dyn Cell[]` remplacé en bloc par un littéral | 900 001 / 2 |
| local `let k : Big[] = [new Big(), …4]` | 900 001 / 100 001 (le tampon seul) |
| local `let mut k = malloc<Big>(2)` ; `k[0] = new Big(); k[0] = new Big(); k[1] = new Big()` | 700 001 / 500 001 (la première valeur de `k[0]` fuit) |
| `let old : dyn Cell = self.cells[i]` avant d'écraser | rien n'est libéré (un second nom, pas un propriétaire) |

La mémoire d'un `malloc` n'est pas initialisée : le compilateur ne peut pas libérer
l'ancienne valeur d'un `store` sans savoir que la case est remplie. Le cas `Shared<T>` fuit
pour la même raison, alors qu'un compte de références rendrait le geste sûr.

**Ce qui bloque** : (1) `malloc<T>` d'un `T` possédé ne remplit pas ses cases (une case nulle
rendrait `release` sûr : test de nul, puis `__dtor` et `free`, ou décrément pour `Shared`) ;
(2) l'affectation `arr[i] = v` n'émet aucune libération de l'ancienne valeur ; (3) le
destructeur de la classe qui détient le tableau ne parcourt pas les éléments ;
(4) aucune collection générique ne peut remplacer le tableau brut :
`ArrayList<Big>` est refusé (« generic collection element `Big*` must be a value or primitive
type… not yet supported »), donc un programme n'a **aucun conteneur sûr** pour des objets.

**Garde** : à écrire — les lignes « local `malloc<Big>(2)` » et « champ `cells : Big[]` »
ci-dessus sous `ALLOC_BALANCED`.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : §363 pour le cas `dyn` ; l'ordre sûr est (1), (2), puis (3). Une libération à
l'écrasement doit rester refusée tant que `elem_ownership.rs` ne prouve pas que la case n'a
qu'un propriétaire, sinon deux noms sur un objet donnent deux `free`.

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
- un retour d'alias `return p;` depuis une entrée dont rien ne prouve la propriété (provenance `Unproven`) ;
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
et `crates/6-tools/axle_cli/tests/integration/launch_result_ir.rs::test_a_thread_handle_result_is_released_by_its_worker`.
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

**Repro** : `of`, `malloc`, `free`, `type`, `drop` sont refusés comme identifiants dès le
lexer (`KEYWORDS`, chaque mot est un jeton propre, jamais `Identifier`), alors que la
grammaire ne réclame pas chacun à toutes ces places.
Les cinq mots sont des entrées de `KEYWORDS` (`keywords.rs` : `type`, `drop`, `malloc`,
`free`, `of`), et `let of : i32 = 1;` est refusé au parse (« expected an identifier,
found `of` »).

**Ce qui bloque** : chaque retrait de `KEYWORDS` doit être justifié production par
production dans la grammaire : aucun retrait n'est sûr sans cette relecture. C'est un
changement de syntaxe visible (CONV-035 : `docs/` et CHANGELOG s'y rattachent).

**Garde** : un mot réservé qui n'apparaît dans aucune production de la grammaire qui le
refuse, à écrire.

**Sévérité** : 🟢 (qualité de la surface, aucune faute de compilation ni de mémoire).

**Dépendances** : `§252` (mot réservé partout, diagnostic muet).

## Conventions

### §341 — Dette que les règles CONV-041 et 043 exposent 🟢

Les règles de réception et de champ nommé sont plus récentes que ces sites. Chacun
reste à convertir ; l'inventaire de CONV-044 (nombre magique) n'est pas fait.

- **CONV-041, fonction libre sur une valeur** : `names_of(program: &Program)` dans
  `crates/6-tools/axle_project/src/ports/surface.rs` (ligne 192), à porter par
  `Program`.
- **CONV-043, tuple lu par `.0` ou par un champ positionnel** : `Scope`
  (`axle_internal_lint/src/passes/scope.rs:14`), `Confined`
  (`axle_internal_lint/src/passes/confine/mod.rs:30`), `Counts`
  (`axle_mcp/src/introspect/matrix.rs:108`) et `Ids` (`axle_mcp/src/introspect/why.rs:368`).
  `ContextFrames`, `TupleLabels` et `Reads` / `Writes` portent déjà un champ nommé.

**Repro** : `rg 'fn names_of' crates` pour CONV-041, et
`rg "struct \w+\((pub )?(bool|Vec<|HashSet<|HashMap<|usize|&)" crates` pour CONV-043
(les structures locales à un module de test y figurent aussi, et ne comptent pas).

**Ce qui bloque** : rien de technique ; c'est du renommage, sans changement de
comportement.

**Garde** : les deux `rg` ne rendent plus rien hors tests ; `cargo test -p axle_sema`
et `cargo test -p axle_project` restent verts. Une règle `axle_internal_lint` sur
la structure à un champ positionnel non-id est à écrire.

**Sévérité** : 🟢 (lisibilité, aucun effet sur le binaire).

**Dépendances** : aucune.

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
`malloc<i32>(20000)` pour sortir de la pile ; la ligne « fuit » ne libère que les
exceptions.

```axle
fn leaveA() : i32 ! IOException {
    let mut buf : i32[] = malloc<i32>(20000);   // avant le try
    buf[0] = 1;
    try { throw IOException("boom"); } finally { print(""); }
    return buf[0];
}

fn leaveB() : i32 ! IOException {
    try {
        let mut buf : i32[] = malloc<i32>(20000);   // dans le try extérieur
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

### §343 — Une tâche annulée en pleine activation fuit ses frames et les blocs de liste du chargeur 🟢

La pile d'activation d'une tâche est construite à la main et la routine de
désallocation du chargeur ne passe jamais dessus.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/activation_stack.rs`.

**Docs** : `.claude/docs/runtime/modules/concurrency.md` (« Not the TEB's fiber-local
words »).

**Repro** : une tâche Windows qui appelle `ActivateActCtx` puis est annulée avant
`DeactivateActCtx` : la frame active et les blocs de `FrameListCache` restent alloués.

**Ce qui bloque** : libérer demande soit `RtlAllocateActivationContextStack` /
`RtlFreeActivationContextStack` résolus dynamiquement dans `ntdll`, soit un parcours de
la liste de cache au teardown du bloc.

**Garde** : à écrire — un test Windows dans `switch/tests.rs` qui annule une tâche entre
activation et désactivation et compte les allocations du tas.

**Sévérité** : 🟢 (fuite bornée à la tâche, jamais de pointeur périmé).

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
rendent une clé libérée sur un slot tombstone.

**Où** : `crates/5-stdlib/axle_stdlib/` (`ArrayList`, `HashSet`, `HashMap`).

**Docs** : `.claude/docs/stdlib/collections.md`.

**Repro** : `list.elementAt(list.capacity() - 1)` sur une liste plus courte lit un slot
non initialisé ; `set.elementAt(slot)` après `set.remove(k)` rend `k` libérée.

**Ce qui bloque** : le protocole d'itération passe par un curseur entier public ; le
rendre privé retire la surface au code utilisateur.

**Garde** : à écrire — un échantillon `compile_pass` qui attend
`IndexOutOfBoundsException`, sous `ALLOC_BALANCED`.

**Sévérité** : 🟡 (lecture hors bornes, clé libérée).

**Dépendances** : `§346`.

### §348 — La copie d'une vue de message rendue par une fonction n'a pas de propriétaire 🟢

`returns_owned_string` s'exécute **avant** `string_acquire` : la copie que la
seconde insère au `return` de `fn msg(e : IOException) : string { return e.message; }`
n'existe pas encore quand la première classe les producteurs, donc l'appelant
n'est pas marqué propriétaire et le tampon fuit à chaque appel.

L'autre forme — une exception jamais lancée — est close : le destructeur
synthétisé libère le slot `message` (possédé par contrat, la copie étant décidée
au site `new`).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/` (`string_acquire`) ;
`crates/2-sema/axle_sema/src/hir_analyses/memory/` (`returns_owned_string`).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md` (« Who owns the message »).

**Repro** : `fn msg(e : IOException) : string { return e.message; }` appelé en boucle.

**Ce qui bloque** : l'ordre des deux passes. `string_acquire` lit
`OwnedStringProducers` pour décider à l'aller ce qu'elle peut céder sans copie,
donc elle doit rester après `returns_owned_string` ; faire reconnaître la copie
qu'elle insère (`__string_clone`, un tampon neuf par construction) comme
producteur demande soit une seconde analyse après elle, soit un stamp posé par
la transformation — une décision de conception, pas un déplacement de ligne.

**Garde** : à écrire — un échantillon `compile_pass` à `ALLOC_BALANCED`.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : `§349`.

### §349 — Une vue du message d'une exception reste non copiée au handler 🟡

Le handler copie le message avant de libérer l'exception, sauf dans cinq formes où la
vue survit à l'objet.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/` (`string_acquire`).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md` (« Who owns the message »).

**Repro** : dans un `catch e`, une vue gardée dans un `string?`, dans un élément de
`string[]`, dans une capture de fermeture, passée à `super(e.message)`, ou lue par
`e?.message`, puis lue après la sortie du handler : le message est déjà libéré.

**Ce qui bloque** : chaque forme est une position où la vue s'échappe du bloc sans que
`string_acquire` la reconnaisse comme une copie à prendre.

**Garde** : à écrire — un échantillon par forme sous `ALLOC_BALANCED`, avec une lecture
du message après la sortie du handler.

**Sévérité** : 🟡 (use-after-free du message).

**Dépendances** : `§348`.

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

### §353 — Quatre synthétiseurs, deux déduplications par programme 🟢

`synthesize_struct` et `synthesize_enum` cherchent le nom dans `program.types` quand la
table de noms de la crate ne le connaît pas, chacun avec sa copie du balayage ;
`synthesize` (classes) et `synthesize_trait` s'arrêtent à la table de noms. Une classe
ou un trait synthétisé hors de la vue partagée vit dans la vue de la crate, que le
passage à la crate suivante vide : la suivante pourrait en synthétiser un second, avec un
second `TypeId`.

**Ce qui est établi** : aucune panne. Sur un projet à deux crates, une exception de la
stdlib (`IOException`) lancée par la dépendance et rattrapée par l'application, et une
classe (`StringBuilder`) nommée en position de signature par la dépendance, restent une
seule identité (sortie 0, build vert).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs`,
`.../synthesize_trait.rs`, `.../synthesize_struct.rs`.

**Ce qui bloque** : rien, la porte unique n'existe pas encore. Elle appartient à
`LowerCtx` : « le type déjà synthétisé pour ce nom de la stdlib, quelle que soit la
portée qui le demande », et les quatre synthétiseurs l'appellent avant de réserver un id.

**Garde** : à écrire — un test de workspace où la dépendance et l'application nomment la
même classe puis le même trait de la stdlib en position de signature seule, et qui
vérifie qu'un seul `TypeId` existe par nom dans `HirProgram::types`.

**Sévérité** : 🟢 (dette de structure ; aucun programme valide n'est refusé aujourd'hui).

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
`.../type_def/trait_source.rs`, `crates/2-sema/axle_sema/src/hir_checks/traits/trait_conformance.rs`.

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (Limits).

**Repro** : une dépendance `pub trait W { fn m(self) : i32; fn f(self) : i32 { return helper(); } }`
avec `pub fn helper() : i32 { return 3; }`, et un `class C : W { pub fn m(self) : i32 { return 1; } }` dans
l'application : E0026 sur `C`.

**Ce qui bloque** : abaisser le corps dans l'espace de noms de la crate qui déclare le trait.
La vue locale de `IdTable` est vidée entre deux crates (`clear_crate_view`) et n'a aucune
porte pour la mettre de côté puis la rétablir le temps d'un corps ; sans elle, un nom du
corps se lit dans la mauvaise crate (capture), d'où le refus plutôt que l'abaissement.

**Garde** : `test_dependency_default_naming_a_free_function_is_refused_not_dropped` et
`test_generic_dependency_trait_default_is_refused_with_its_reason` (`crates/2-sema/axle_sema/src/tests/workspace_traits.rs`).

**Sévérité** : 🟡 (un défaut riche d'une bibliothèque doit être réécrit dans l'implémenteur).

---

## Preuves et contexte

*Relevé du 2026-10-24, sur `target/debug/axle.exe` reconstruit après la refonte de
sema et de codegen. Une entrée ci-dessus n'est ouverte que si une ligne de ce tableau
la confirme ; un chemin cité plus haut a été remis à jour contre l'arbre.*

### Verdict par entrée

| id | Verdict | Preuve |
|---|---|---|
| `§280` | ouvert | `let g = spawn work(); let h = g;` : le HIR n'émet aucun `cancel_future_handle` (`--emit hir`) ; sans la copie, `cancel_future_handle(local#0)` est émis. `Flow::mint` n'est appelé que pour un lancement ; une copie est laissée à son propriétaire (`handles/abandoned.rs`, doc de `abandoned_future_handles`). |
| `§108` | ouvert | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `collect_handle_index_escapes` (`program/collectors.rs:86`) ; garde `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` présente. |
| `§0.0` | ouvert | `ResultDrop` ne porte que `None`, `String`, `Shared`, `Owned` (`coro/types.rs:40-52`), et sa doc dit qu'un tableau ne libère rien ; `SlotDrop::from_abi` décode `ASYNC_DROP_ARRAY` pour un champ de frame seulement. |
| `§363` | ouvert | `drop_owned_object_nullable` ne reconnaît que `HeapOwned` et `Nullable<HeapOwned>` (`program/owned_object.rs:37-41`) ; E0709 ne garde que le champ (`trait_field_gate.rs`). Mesure ci-dessous. |
| `§364` | ouvert | Mesure ci-dessous : 7 000 allocations / 5 000 libérations (`malloc<Big>(2)` réécrit), 9 000 / 1 000 (littéral de quatre objets), par 1 000 itérations. |
| `§174` | ouvert | `launch_result/proofs.rs`, `handover/fate.rs::thread_result_walk` (l. 93) présents ; les trois tests cités existent (`handover/tests.rs`, `launch_result_ir.rs` ×2) ; les deux échantillons de résultat `string` existent sous `tests/samples/compile_pass/memory/`. |
| `§340` | ouvert | `axle check` sur le repro : `E0001 class ListIterator is not generic`. Garde `compile_fail/generics/mutual_generic_cycle.axle` ajoutée. |
| `§281` | ouvert | `KEYWORDS` contient `type`, `drop`, `malloc`, `free` (`keywords.rs:31,61,63,64`) et `of` (l. 87) ; `let of : i32 = 1;` : « expected an identifier, found `of` ». |
| `§341` | ouvert, rétréci | `TupleLabels` (`ty/tuple.rs:42`) et `Reads` / `Writes` (`query/local_collect.rs:186,216`) portent un champ nommé : retirés de l'inventaire. Restent `names_of` (`ports/surface.rs:192`), `ContextFrames` (`profile/mod.rs:95`), `Scope`, `Confined`, `Counts` et `Ids`. |
| `§342` | ouvert, repro corrigé | Le repro d'origine (`throw new IOException`) ne compile plus (`new` redondant en position de `throw`) et sa forme (local dans l'unique `try`) ne fuit pas. Les deux formes qui fuient sont mesurées ci-dessous. |
| `§343` | ouvert | `activation_stack.rs` porte toujours `FrameListCache` et aucun appel à `RtlFreeActivationContextStack`. Windows seulement : non rejoué. |
| `§344` | ouvert, non rejoué | La passe n'a pas de notion de résultat-projection (`own_arg_temps.rs` : un champ lu « nomme un stockage que son conteneur possède », test `test_owes_release_refuses_a_field_projection`). Mon essai (`take()` suivi de `free(b)`) double-libère parce que `h` libère déjà le tampon : il ne reproduit pas la fuite du receveur. |
| `§345` | ouvert, repro remplacé | `trait Named<T> : Source<T>` avec `pull(self) : string` pour `Named<i32>` : `✓ Check successful`. Le slot `ArrayList<T>` dans un trait est refusé par E0014 à la déclaration. |
| `§346` | ouvert | `for (k of set) { set.remove(k); print(k); }` : `✓ Check successful`, avec ou sans parenthèses. `collections.md:212` le dit : « Not refused ». |
| `§347` | ouvert | `ArrayList.elementAt` : `return self.data[slot]` (`arraylist.axle:112`), borné par la capacité ; `HashSet.elementAt` : `return self.keys[slot]` (`hashset.axle:98`), sans lecture de l'octet de contrôle. |
| `§348` | ouvert | `fn msg(e : IOException) : string { return e.message; }` appelée une fois par exception : 2 000 allocations / 0 libération, contre 1 000 / 1 000 sans l'appel. L'ordre est celui de la fiche : `returns-owned-string`, puis `string-acquire` (`pipeline/clean_program.rs`, `AFTER_PRE_CHECK`). |
| `§349` | ouvert, non rejoué | `string_acquire/exception.rs` copie une lecture de `message` qui sort du handler (`test_acquire_copies_a_message_read_that_outlives_the_exception` : retour copié, mesure non copiée) ; les cinq formes de la fiche n'ont pas de test. |
| `§351` | ouvert | `instantiate_nested_generics` → `named_instance(ctx, pretty: String, …)` (`types/mod.rs:163,205`) ; le test `test_named_instance_unregistered_name_reports_internal_error` existe (`types/tests.rs:92`). |
| `§353` | ouvert | `synthesize_struct` s'arrête sur `lookup_type` puis balaie `program.types` ; `synthesize` et `synthesize_trait` s'arrêtent à la table de noms. |
| `§354` | ouvert | `trait_default_not_carried` (`error/msg/oop.rs:111`, raisons `carry_reason::*`) ; `trait_default_carry.rs` ; les deux tests cités existent (`src/tests/workspace_traits.rs`). |

### Repros rejoués

Programmes dans `/tmp/ledger/`, `axle build -O 0 --alloc-stats`, 1 000 itérations sauf
mention.

| Entrée | Programme | allocs / frees |
|---|---|---|
| `§363` | `runM2` : `let c : dyn Cell = m.make(f)` sur 100 000 itérations | 200 000 / **0** |
| `§363` | `runN2` : la classe concrète, même boucle | 200 000 / 200 000 |
| `§364` | `let mut k = malloc<Big>(2); k[0] = new Big(); k[0] = new Big(); k[1] = new Big();` | 7 000 / 5 000 |
| `§364` | `let k : Big[] = [new Big(), new Big(), new Big(), new Big()];` | 9 000 / 1 000 |
| `§342` | `leaveA` : local avant le `try`, site = `throw` | 2 000 / **1 000** |
| `§342` | `leaveB` : local dans le `try` extérieur, site dans un `try` intérieur | 2 000 / **1 000** |
| `§342` | témoins : site = appel ; local dans l'unique `try` | 2 000 / 2 000 |
| `§348` | `msg(e)` appelée dans le `catch` | 2 000 / **0** (base : 1 000 / 1 000) |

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
