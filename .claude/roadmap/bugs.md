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
| `§108` | Handle dont l'index sort en `i64` garde sa place de registre | 🟢 | sema · drop_insertion / stdlib net |
| `§0.0` | `AsyncDropKind::of_value` rend `None` pour un tableau : résultat écarté sans libération | 🟢 | sema · launch_result / async_drop |
| `§174` | Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) | 🟡 | sema · launch_result |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | 🟢 | sema · instanciation |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | 🟢 | front-end · lexer |
| `§341` | Dette que les règles CONV-041 et 043 exposent | 🟢 | conventions |
| `§342` | Un `throw`, une allocation, un `await`, une `async fn` ou un local du `try` extérieur fuient encore au-delà d'un `finally` | 🟢 | sema · drop_insertion |
| `§343` | Tâche annulée en pleine activation : frames et blocs de liste en cache non libérés | 🟢 | runtime · switch |
| `§344` | Le récepteur fuit quand le résultat en est une projection | 🟢 | sema · drop_insertion |
| `§345` | Supertraits génériques sans arguments de type ; slot de contrat sur une classe générique non lié | 🟢 | sema · traits |
| `§346` | Liaison de `for … of` lue après `set.remove(k)` : use-after-free non refusé | 🟡 | sema · stdlib |
| `§347` | `elementAt(slot)` public et non validé sur les collections | 🟡 | stdlib · collections |
| `§348` | La copie d'une vue de message rendue par une fonction n'a pas de propriétaire | 🟢 | sema · string_acquire |
| `§349` | Vue du message d'une exception non copiée au handler (cinq formes) | 🟡 | sema · string_acquire |
| `§351` | Un nom d'instance est une chaîne que `resolve_type_in` doit relire | 🟢 | sema · generics |
| `§353` | Les quatre synthétiseurs de types de la stdlib n'ont pas la même déduplication par programme | 🟢 | sema · stdlib_class |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | 🟡 | sema · traits |
| `§355` | Un appel par une valeur de type trait générique n'est pas substitué | 🟢 | sema · traits |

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
`handles_unread_at_exit`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/future_handle.rs`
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
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/collectors.rs`
(`collect_handle_index_escapes`) ; `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/release.rs`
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

**Garde** : à écrire — `tests/samples/compile_fail/generics/mutual_generic_cycle.axle`
avec le repro ci-dessus et l'attente E0001 (le diagnostic que `generics.md` donne
pour ce refus) ; après correction il devient un `compile_pass` de sortie 0, suivi de
`ArrayList.iterator()` dans le stdlib.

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
> **À reconfirmer :** l'appartenance exacte de chacun de ces cinq mots à `KEYWORDS` n'a
> pas été relue ligne à ligne.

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
  `Program` ; `names_of(f, ids)` dans
  `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/future_handle.rs`
  (ligne 328), à porter par le propriétaire de la liste d'ids.
- **CONV-043, tuple lu par `.0`** : `clears.0` et `cancels.0` dans le même
  `future_handle.rs` (lignes 306 et 325), et une trentaine de structures à un champ
  positionnel, dont `ValuedReturn(bool)` (lu `scan.0`, `launch_result/proofs.rs:119`),
  `LocalReadCollector` (`redundancy/dce.rs:106`), `FnValues` et `ParamWrites`
  (`nullability/param_nullability.rs:143`, `:164`), `UsedParams`
  (`length/field_len/constructors.rs:142`), `DeclaredScan`
  (`gather_prefetch/declared.rs:36`), `ClassFamilies` et `Positions`
  (`loop_bounds_hoist/writes.rs:19`, `nest.rs:140`), `Vocabulary`
  (`annotation/vocabulary.rs:121`), `ContextFrames`
  (`axle_runtime/src/profile/mod.rs:95`), `TupleLabels` (`axle_hir/src/ty/tuple.rs:38`).

**Repro** : `rg 'fn names_of|clears\.0|cancels\.0' crates` pour CONV-041, et
`rg "struct \w+\((pub )?(bool|Vec<|HashSet<|HashMap<|usize|&)" crates` pour CONV-043
(les structures locales à un test y figurent aussi).

**Ce qui bloque** : rien de technique ; c'est du renommage, sans changement de
comportement.

**Garde** : les deux `rg` ne rendent plus rien hors tests ; `cargo test -p axle_sema`
et `cargo test -p axle_project` restent verts. Une règle `axle_internal_lint` sur
la structure à un champ positionnel non-id est à écrire.

**Sévérité** : 🟢 (lisibilité, aucun effet sur le binaire).

**Dépendances** : aucune.

### §342 — Un local déclaré dans le `try` extérieur, ou un nœud autre qu'un appel, fuit au-delà d'un `finally` 🟢

La liste que le rejeu de sortie de frame (`exit release`) exécute après les `finally`
ne vient que d'un site d'appel (`UnwindCleanups::withheld`) et ne couvre que les
locaux déclarés *avant* le `try` extérieur.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (`unwind_withheld`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/exit_release.rs`.

**Docs** : `.claude/docs/codegen/lowering/exceptions.md` (« What a `finally` withholds »,
« When the release is owed »).

**Repro** :

```axle
fn leave() : i32 ! IOException {
    try {
        let buf : i32[] = malloc<i32>(8);   // déclaré dans le try extérieur
        throw new IOException("boom");      // un throw n'enregistre aucune libération
    } finally {
        print("done");
    }
    return 0;
}

fn main() : i32 {
    try { leave(); } catch e : IOException { }
    return 0;
}
```

Même fuite pour une allocation, un `await`, une `async fn` et un local déclaré dans le
corps du `try` extérieur : aucun n'est un appel qui porte la liste.

**Ce qui bloque** : seul un site d'appel porte `withheld`, et seuls les locaux définis
sur tous les chemins vers la queue de rethrow y sont listés.

**Garde** : à écrire — un échantillon `compile_pass` à `ALLOC_BALANCED` qui lance dans un
`try`/`finally` extérieur après une allocation.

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

**Repro** : `trait Source<T> { fn items(self) : ArrayList<T>; }` implémenté par une
classe qui rend `ArrayList<i32>` : le slot n'est pas lié au `T` du trait.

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

### §351 — Un nom d'instance est une chaîne que `resolve_type_in` doit relire 🟢

Une occurrence imbriquée (`Shared<Model<i32>>`, `Model<i32>[]`) est réécrite en nom
d'instance par `instantiate_nested_generics`, puis `resolve_type_in` cherche ce nom dans la
table de noms de la crate. La fragilité est cet aller-retour par une chaîne : tout fait
mémoïsé pour le programme entier dont la projection par crate n'est inscrite que sur le
chemin de création rouvre le défaut, et il apparaît comme un E0014 sur un type bien écrit.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/types/mod.rs` (`instantiate_nested_generics`,
`named_instance`), `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/build.rs`,
`crates/2-sema/axle_sema/src/hir_builder/tables/names.rs` (`bind_instance_name`).

**Docs** : `.claude/docs/sema/lowering/stdlib-class-synthesis.md` (« Generic instantiation »).

**Repro** : la matrice de `tests/workspace.rs` (forme × forme d'imbrication × dépendance directe,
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
`test_generic_dependency_trait_default_is_refused_with_its_reason` (`tests/workspace_traits.rs`).

**Sévérité** : 🟡 (un défaut riche d'une bibliothèque doit être réécrit dans l'implémenteur).

### §355 — Un appel par une valeur de type trait générique n'est pas substitué 🟢

`fn drain(source : Source<i32>) : i32 { return source.pull(); }` est refusé :
`source.pull()` est typé `T` (le paramètre du trait) au lieu de `i32`. `Source<i32>`
en position de paramètre est abaissé en `HirType::User(Source)` — les arguments n'ont
aucun porteur — donc la substitution que `signature_matches` fait pour une clause de
classe n'a rien à lire au site d'appel.

**Où** : `crates/0-base/axle_hir/src/ty/mod.rs` (`HirType::User`), la frappe des
appels de méthode sur un receveur de type trait (`crates/2-sema/axle_sema/src/hir_builder/expr/`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (Limits).

**Repro** : le programme de
`crates/2-sema/axle_sema/src/tests/workspace.rs::test_workspace_generic_trait_declared_by_dependency_is_nameable`,
dont le `drain` appelle `source.pull()`.

**Ce qui bloque** : porter les arguments d'un type trait-typé jusqu'au site d'appel —
une variante `HirType` (montée de `CURRENT_SCHEMA_VERSION`) ou une table par paramètre —
puis substituer dans la frappe de l'appel. Ce n'est pas une correction locale.

**Garde** : à écrire — un `compile_pass` du repro.

**Sévérité** : 🟢 (un programme valide est refusé ; rien n'est mal compilé).

**Dépendances** : `§345`.
