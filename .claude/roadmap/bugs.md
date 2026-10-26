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
| `§280` | Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie | 🟡 | sema · handle_flow |
| `§364` | Une case de tableau `Shared<U>[]` écrasée ne décrémente pas l'ancienne valeur ; un littéral `[new T(), …]` n'en libère pas les éléments | 🟡 | sema · drop_insertion · elem_ownership |
| `§370` | Deux champs `T[]` qui se partagent un élément le libèrent deux fois, sans `unsafe` (netaudit `--snap`) | 🟡 | sema · drop_insertion (à diagnostiquer) |
| `§371` | Les objets d'une classe sans destructeur rangés dans un `T[]` ne sont libérés par personne : seul le tampon l'est | 🟡 | sema · drop_insertion · elements |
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

## Fuites et libérations de mémoire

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

### §366 — La valeur qu'un local `dyn Trait` réaffecté remplace n'est pas libérée 🟢

Le teardown d'une valeur `dyn Trait` existe : `DropTraitObject` couvre une
liaison locale, un retour, un paramètre `own`, et l'élément d'un `dyn Trait[]`
local prouvé ; un champ `dyn Trait[]` est parcouru par le destructeur synthétisé
de sa classe (44 destructeurs dans netaudit). Reste la **réaffectation** :

`let mut c : Cell = new Big(1); c = new Big(2);` libère la dernière valeur à la
sortie de portée mais pas celle que le store remplace.
`is_reclaimable_local_ty` ne reconnaît que `HeapOwned`, et n'a pas la table des
traits pour distinguer `User(trait)` d'une classe.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/bindings/reclaimable_ty.rs`,
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/reclaim/local_reclaim.rs`.

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« `dyn Trait`
values »).

**Repro** : la réaffectation ci-dessus, sous `--alloc-stats` en boucle.

**Ce qui bloque** : `is_reclaimable_local_ty` prend un `HirType` nu ; il lui faut
le prédicat « ce type est un trait », donc la table des traits dans
`ReclaimInputs` (le reclaim émet déjà `mk_dec_stmt`, qui sait produire
`DropTraitObject`).

**Garde** : à écrire — un échantillon `ALLOC_BALANCED` de la réaffectation.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

### §370 — Deux champs `T[]` qui se partagent un élément le libèrent deux fois, sans `unsafe` 🟡

`netaudit --snap 3000` écrit sa capture puis abandonne avec `axle: DOUBLE FREE of 0x… (272 bytes)`
(`--alloc-stats`), à -O0 comme à -O1. Le tracker, qui garde maintenant la taille du bloc et les
chemins d'appel (`axle profile`), le décompose ainsi : allocation dans `Journal.programName >
strip > Row::__ctor > Flex::__ctor` (le tableau d'enfants d'un `Row`), première et seconde
libération au même endroit : `View::__dtor > Root::__dtor > Column::__dtor > Flex::__dtor >
DataGrid::__dtor > Row::__dtor > Flex::__dtor`.

Le `DataGrid` de zaffre garde les mêmes widgets dans deux champs `dyn Widget[]` : `build()`
fait `self.spare[n] = w;` puis `self.cells[i] = self.spare[i];`. Le destructeur synthétisé
libère les deux tableaux **élément par élément**, donc chaque cellule est détruite deux fois.

Ce n'est pas propre à netaudit. Réduit à 15 lignes, sans `unsafe` :
`class Holder { a : Item[] = malloc<Item>(2); b : Item[] = malloc<Item>(2); pub fn fill(mut self)
: void { self.a[0] = new Item(1); self.b[0] = self.a[0]; } }` avec un `Item` qui a un `drop()`,
puis `new Holder().fill()` : `drop` s'exécute deux fois, puis `DOUBLE FREE of … (4 bytes)`.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/synth_dtor/` (`ElementOwnership::owns_objects()`,
le champ `T[]` est supposé posséder ses éléments), et la preuve qui lui manque, du côté de
`elements/element_reclaim.rs` (`FieldElementOwners`, qui n'est consulté que pour la libération
au remplacement, pas pour celle du destructeur).

**Docs** : `.claude/docs/memory/runtime/destructors.md`, `.claude/docs/sema/transforms/drop-insertion.md`
(« Field reclaim »), `.claude/docs/errors/codes/` (E0526, la moitié visible de ce motif).

**Ce qui bloque** : deux issues, qui changent ce qui compile. Refuser, à la compilation, le store
d'un élément lu dans un champ `T[]` possédé vers un autre emplacement possédé (E0526 couvre déjà
des cas voisins), ou ne plus libérer par élément le champ `T[]` dont un élément est lu ailleurs
dans le programme (la preuve de `FieldElementOwners`, appliquée au destructeur aussi) : le coût est
une fuite à la place du double free, la direction que le noyau choisit partout.

**Garde** : un `compile_fail` (ou un `ALLOC_BALANCED`) du repro de 15 lignes ; et, pour netaudit,
`na.exe --snap 3000` qui sort avec le code 0.

**Sévérité** : 🟡 (le tracker `--alloc-stats` détecte la seconde libération et abandonne ; sans lui, c'est
une corruption du tas).

**Dépendances** : aucune.

### §371 — Les objets d'une classe sans destructeur rangés dans un `T[]` ne sont libérés par personne 🟡

`ArrayElementCleanup::classify` ne nomme `DtorThenFree` que pour une classe qui a un
destructeur (`has_dtor`) ; une classe sans destructeur rend `None` (test
`test_classify_bare_class_without_dtor_is_none`). Le tampon est libéré, les objets qu'il
contient ne le sont pas, alors que `new P(…)` les a alloués sur le tas.

**Où** : `crates/0-base/axle_hir/src/stmt/element_cleanup.rs` (`classify_with`),
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/elem_ownership.rs`
(`has_per_slot_teardown`, `holds_heap_class`).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`,
`.claude/docs/memory/tiers/dynamic-arrays.md`.

**Repro** : `class P { pub n : i32; constructor(n : i32) { self.n = n; } }`, puis
`fn mk() : P[] { let mut a : P[] = malloc<P>(2); a[0] = new P(1); a[1] = new P(2); return a; }`
et `let x : P[] = mk();` dans `main`, sous `axle build -O 0 --alloc-stats` : 3 allocations,
1 libération. gesso en est une instance : `ProcInfo`, `SocketInfo` n'ont pas de `drop()`.

**Ce qui bloque** : le gate `has_dtor` de `has_per_slot_teardown` suppose qu'une classe sans
destructeur n'a rien à libérer par case, ce qui est faux pour un objet de tas. Le corriger
demande de nommer `DtorThenFree` pour une classe de tas sans destructeur (le codegen saute
déjà le destructeur absent, `emit_dtor_then_free`), et de borner l'élargissement : un struct
ou un enum est rangé en ligne, une classe handle stocke un index de registre, et un objet
promu sur la pile ou dans une arène ne se libère pas par `free`.

**Garde** : un `ALLOC_BALANCED` du repro ci-dessus, et le corpus d'intégration en entier (c'est
le tripwire anti-double-free).

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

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
| `§280` | ouvert, copie déclarée corrigée | `let g = spawn work(); let h = g;` émet désormais un `cancel_future_handle` sur le propriétaire (`Flow::rebind`, `Flow::revive_release`, `walk/alias.rs` ; gardes `test_abandoned_handle_copy_*` dans `handles/abandoned.rs`). Restent ouverts : l'affectation `h = g;` (durées de vie non ordonnées) et `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; await fs[0];`, qui n'émet aucun cancel pour `fs[1]` — la libération est indexée par `LocalId`, donc pas d'élément. |
| `§108` | ouvert | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `collect_handle_index_escapes` (`program/collectors.rs:86`) ; garde `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` présente. |
| `§0.0` | ouvert | `ResultDrop` ne porte que `None`, `String`, `Shared`, `Owned` (`coro/types.rs:40-52`), et sa doc dit qu'un tableau ne libère rien ; `SlotDrop::from_abi` décode `ASYNC_DROP_ARRAY` pour un champ de frame seulement. |
| `§364` | ouvert, réduit aux cases `Shared<U>[]` | Mesure ci-dessous : 800 010 allocations / 10 libérations (`Shared<Big>[]` réécrit). Le local `malloc<Big>(2)` réécrit et le champ `Big[]` sont corrigés (gardes `ALLOC_BALANCED`) ; le littéral n'a pas été remesuré. |
| `§370` | ouvert, cause trouvée | Réduit à 15 lignes sans `unsafe` (`self.b[0] = self.a[0]` entre deux champs `Item[]`), `DOUBLE FREE` mesuré avec `--alloc-stats`. Le tracker donne les chemins d'allocation et de libération. |
| `§174` | ouvert | `launch_result/proofs.rs`, `handover/fate.rs::thread_result_walk` (l. 93) présents ; les trois tests cités existent (`handover/tests.rs`, `launch_result_ir.rs` ×2) ; les deux échantillons de résultat `string` existent sous `tests/samples/compile_pass/memory/`. |
| `§340` | ouvert | `axle check` sur le repro : `E0001 class ListIterator is not generic`. Garde `compile_fail/generics/mutual_generic_cycle.axle` ajoutée. |
| `§281` | ouvert | `KEYWORDS` contient `type`, `drop`, `malloc`, `free` (`keywords.rs:31,61,63,64`) et `of` (l. 87) ; `let of : i32 = 1;` : « expected an identifier, found `of` ». |
| `§342` | ouvert, repro corrigé | Le repro d'origine (`throw new IOException`) ne compile plus (`new` redondant en position de `throw`) et sa forme (local dans l'unique `try`) ne fuit pas. Les deux formes qui fuient sont mesurées ci-dessous. |
| `§344` | ouvert, non rejoué | La passe n'a pas de notion de résultat-projection (`own_arg_temps.rs` : un champ lu « nomme un stockage que son conteneur possède », test `test_owes_release_refuses_a_field_projection`). Mon essai (`take()` suivi de `free(b)`) double-libère parce que `h` libère déjà le tampon : il ne reproduit pas la fuite du receveur. |
| `§345` | ouvert, repro remplacé | `trait Named<T> : Source<T>` avec `pull(self) : string` pour `Named<i32>` : `✓ Check successful`. Le slot `ArrayList<T>` dans un trait est refusé par E0014 à la déclaration. |
| `§346` | ouvert | `for (k of set) { set.remove(k); print(k); }` : `✓ Check successful`, avec ou sans parenthèses. `collections.md:212` le dit : « Not refused ». |
| `§347` | ouvert | `ArrayList.elementAt` : `return self.data[slot]` (`arraylist.axle:112`), borné par la capacité ; `HashSet.elementAt` : `return self.keys[slot]` (`hashset.axle:98`), sans lecture de l'octet de contrôle. |
| `§351` | ouvert | `instantiate_nested_generics` → `named_instance(ctx, pretty: String, …)` (`types/mod.rs:163,205`) ; le test `test_named_instance_unregistered_name_reports_internal_error` existe (`types/tests.rs:92`). |
| `§354` | ouvert | `trait_default_not_carried` (`error/msg/oop.rs:111`, raisons `carry_reason::*`) ; `trait_default_carry.rs` ; les deux tests cités existent (`src/tests/workspace_traits.rs`). |

### Repros rejoués

Programmes dans `/tmp/ledger/`, `axle build -O 0 --alloc-stats`, 1 000 itérations sauf
mention.

| Entrée | Programme | allocs / frees |
|---|---|---|
| `§364` | `let k : Big[] = [new Big(), new Big(), new Big(), new Big()];` (non remesuré) | 9 000 / 1 000 |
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
