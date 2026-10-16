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
| `§280` | Abandon d'un handle de tâche : ensemble *must* qui laisse fuir | 🟡 | sema · handle_flow |
| `§141` | `Shared<T>` produit par un appel, jamais lié, jamais décrémenté | 🟡 | sema · drop_insertion |
| `§122` | Local réaffecté : l'objet de sa déclaration n'a aucun destructeur | 🟡 | sema · drop_insertion / arène |
| `§103` | Sortie qui retient les opérandes d'un appel (repro : rétention requise) | 🟡 | sema · drop_insertion / escape |
| `§108` | Handle dont l'index sort en `i64` garde sa place de registre | 🟢 | sema · drop_insertion / stdlib net |
| `§0.0` | Champ `T[]` d'une frame de coroutine qui fuit à l'annulation | 🟢 | sema · async_lowering / runtime |
| `§226` | Tampon `message` d'une exception attrapée jamais libéré | 🟡 | runtime · exception / sema |
| `§107` | `finally` qui retient le plancher d'un `try` n'acceptant pas la classe | 🟢 | sema · drop_insertion / codegen |
| `§174` | Résultat d'une entrée `Thread` non couvert (`string`, objet possédé) | 🟡 | sema · launch_result |
| `§227` | Tests `axle_stdlib` qui deadlockent en exécution parallèle | 🟡 | stdlib · carriers |
| `§177` | Pile de contextes d'activation partagée entre les tâches (Windows) | 🟢 | runtime · stack/switch |
| `§237` | `E0508` inatteignable dans l'ordonnancement des checks | 🟡 | sema · checks |
| `§282` | Refus de nom de bibliothèque re-décidé par les pré-passes | 🟡 | sema · hir_builder |
| `§284` | Nom de prélude déclaré par une crate masque le prélude des autres | 🟡 | sema · hir_builder |
| `§283` | Refus nommé perdu sur six sites de spéculation du parseur | 🟡 | parseur |
| `§281` | Exemples de `docs/` non compilés ; mots réservés sans contexte | 🟢 | front-end · doc |

## Fuites et libérations de mémoire

### §280 — La libération d'un handle abandonné est un ensemble *must*, donc elle laisse fuir ce qu'un chemin seul abandonne 🟡

La libération d'un handle de tâche abandonné lit désormais
`Unread::EveryPath` — le dual de l'ensemble d'E0769, joint par **intersection** :
un refus peut reposer sur un chemin qui abandonne un emprunt, une libération non,
puisqu'elle est émise à *chaque* sortie de portée. Un handle qu'**un** chemin lit
est donc absent de l'ensemble, et fuit sur le chemin qui l'abandonne.

Formes laissées en fuite, chacune pour ne pas libérer sous un propriétaire
survivant :

- un handle **confié sur une branche seulement** (`if (c) { b.f = g; }`) : le
  chemin qui ne le lit pas ne le libère pas ;
- un handle **écrasé** sans lecture : seul le dernier est libéré ;
- une copie (`let h = g;`) : `settle` solde les deux noms, donc aucun n'est
  libéré — pré-existant, inchangé ;
- un `Future<T>[]` drainé en partie : les tableaux sont hors de l'ensemble.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/flow.rs`
(`Flow::settle`, `Flow::unread`), `…/handle_flow/mod.rs` (enum `Unread`,
`handles_unread_at_exit`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/future_handle.rs`
(`abandoned_future_handles`).

**Docs** : `.claude/docs/concurrency/handle-space.md` (« An abandoned task reads as
consumed »), `.claude/docs/sema/transforms/drop-insertion.md` (« Off-ledger releases »).

**Repro** : la fonction `run(take : bool)` de la fixture de
`invariants.rs::a_conditionally_handed_on_handle_is_not_cancelled` — `if (take) { b.f = g; }`
puis `return b;` avec `g` issu de `spawn`. Sur la branche `!take`, `g` est lu par
aucun chemin qui le transfère ; la libération n'est pas émise, donc la tâche est
abandonnée sans annulation.

**Ce qui bloque** : l'ensemble *must* ne stampe une libération qu'à une sortie où
le handle n'est lu par **aucun** chemin. Émettre une libération par sortie (au lieu
d'une seule à la sortie partagée, comme le commente `Unread`) exige de porter la
décision par arête de sortie dans `drop_insertion`, et un handle lu sur un
chemin reste à la charge de son propriétaire : c'est le choix de conception à
trancher, pas un correctif local.

**Garde** : `invariants.rs::a_conditionally_handed_on_handle_is_not_cancelled`
épingle le non-stamp (avec un abandon inconditionnel en contre-épreuve de
non-vacuité), et
`compile_pass/concurrency/task_handle_stored_on_one_path_is_left_to_its_owner.axle`
en est la forme exécutable.

**Sévérité** : 🟡 fuite (jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; lié au refus E0769 (`.claude/docs/errors/codes/concurrency.md`).

### §141 — Un `Shared<T>` produit par un appel et jamais lié n'est jamais décrémenté 🟡

```axle
class Store {
    vox : i32[],
    constructor() { self.vox = malloc<i32>(8); self.vox[1] = 5; }
    pub fn getVox(self, i : i32) : i32 { return self.vox[i]; }
}

fn make() : Shared<Store> { return new shared Store(); }

fn main() : i32 {
    return make().getVox(1);   // aussi : `make().n` sur un champ
}
```

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/own_arg_temps.rs`
(`needs_a_name`) ; `crates/2-sema/axle_sema/src/hir_passes/memory/materialize_temps.rs`
(seule la `string` y est nommée) ; `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handle_decl.rs`
(`handle_variable_decl`, qui pose le dec de sortie d'un local `Shared`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/refcount_balance.rs`.

**Docs** : `.claude/docs/memory/ownership/` (le compte d'un handle fort) ;
`.claude/docs/sema/analyses/effects.md` (§ `materialize_temps` — le binding qu'un
passage doit recevoir).

**Repro** : le bloc ci-dessus (`make().getVox(1)`, aussi `make().n` sur un champ). Le
handle rendu par `make()` n'a pas de nom ; `--alloc-stats` montre `frees=0`, le tampon
`vox` n'est jamais libéré parce que le destructeur du `Store` ne court jamais. Fuite,
jamais double libération.

**Ce qui bloque** : le compte n'est rendu qu'à un nom. Aucun passage ne nomme un handle
fort non lié : `needs_a_name` ne couvre qu'un tableau ou un `HeapOwned`,
`materialize_temps` qu'une `string`. Le correctif est local en apparence : étendre
`needs_a_name` à `is_strong_refcounted()`, et lire la position receveur (argument 0 d'un
appel de méthode, vu à travers `CastKind::SharedPayload`) comme une position
d'argument. Le local minté est un init frais que `rc::classify_init` compte et
`handle_decl` décrémente ; il n'a pas été vérifié que la chaîne le fait sans régression
sur les autres temporaires.

Le CHANGELOG 0.17.0 (« A `Shared` built inline as a constructor argument ») ferme un
cousin voisin par un autre chemin ; > **À reconfirmer :** ce cas-ci (appel rendu, sans
argument de constructeur) reste ouvert d'après le code lu, non reproduit ici.

**Garde** : le repro en `compile_pass` avec `EXPECTED_EXIT: 5` et `// ALLOC_BALANCED`
(le marqueur est compté par `crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`).
Le sample doit rougir avant la correction.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

### §122 — Un local réaffecté laisse l'objet de sa déclaration sans destructeur 🟡

```axle
fn run(n : i64) : i64 {
    let prev : Tracker = new Tracker(10);   // <- celui-ci n'est jamais détruit
    let i : i64 = 1;
    while (i <= n) {
        prev = new Tracker(10 + i);         // chaque réaffectation en détruit un
        i = i + 1;
    }
    return 0;
}
```

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (la pose du
`StackDtor` de sortie de portée sur un local) ; `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs`
(le registre de destructeurs de l'arène).

**Docs** : `.claude/docs/memory/runtime/destructors.md` (« Destructors, `defer`, RAII ») ;
`.claude/docs/memory/tiers/` (l'arène et son rewind).

**Repro** : le bloc ci-dessus. Le sample `tests/samples/compile_pass/concurrency/arena_across_suspend.axle`
(lu par `crates/6-tools/axle_cli/tests/integration/arena_handover_ir.rs`) construit
huit `Tracker`, quatre par tâche, et son compte `ctr.hits` rapporte deux destructeurs
manquants, un par tâche. > **À reconfirmer :** le compte exact et l'exécution n'ont pas
été rejoués ici ; l'entrée rapporte le compte, elle n'établit pas encore *lequel*
objet manque.

**Ce qui bloque** : le mécanisme décrit est que le `StackDtor` de sortie de portée sur
un local réaffecté s'exécute sur le dernier objet seulement, pendant que chaque objet
de l'arène a déjà enregistré le sien. > **À reconfirmer :** le mécanisme est celui de
l'entrée, non relu dans `drop_insertion`. La forme est déjà nommée comme second mode
d'échec par `tests/samples/compile_pass/memory/arena_runs_user_destructor.axle` (lignes
26-30), sans que son compte la couvre.

Le garde de l'arène par tâche distingue un rewind légitime d'un rewind étranger par
`ctr.first` (sortie 3), pas par `hits` : le compte de destructeurs n'est qu'un témoin
secondaire, ce qui explique que la fuite n'ait pas été vue.

**Garde** : un échantillon `compile_pass` qui attend **huit** destructeurs pour huit
constructions, dans la forme ci-dessus ; il doit rougir aujourd'hui.

**Sévérité** : 🟡 (objet sans destructeur, fuite de ressource observable).

**Dépendances** : aucune.

### §103 — Une sortie retient les opérandes d'un appel — mais sur le repro de cette entrée, la rétention est **requise** 🟡

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/collectors.rs`
(`collect_exit_escaping_locals`, `ExitEscapeCollector`, qui décide si le résultat d'un
appel peut nommer le stockage d'un de ses opérandes) ; `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/release.rs`
(`Withheld`).

**Docs** : `.claude/docs/memory/ownership/escape-analysis.md`, sections « What a call's
result may be made of », « Freshness is not independence » et « A dependence fact
reaches a fresh result, never a projection » — la décision est écrite là.

**Repro** : `let h = new Holder(); return h.field();`, où `field()` rend `self.buf`. Sur
un `Holder` à champ `i8[]`, la sortie retient `h` et `--alloc-stats` compte 3000
allocations pour zéro libération. > **À reconfirmer :** les chiffres sont ceux de l'entrée
d'origine, non rejoués ici.

**Ce qui bloque** : le repro ne demande pas ce que l'entrée croyait. `field()` rend le
stockage même de l'opérande : le retenir est la seule lecture correcte. Élaguer `h`
libérerait `h.buf` par le destructeur synthétisé du `Holder`, alors que l'appelant le
libère aussi (double libération). Le corpus pince déjà cette forme :
`ownership/getter_result_relayed_through_a_local.axle` et
`ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`.

Ce qui manque vraiment est un fait de **dépendance** (« de quoi le résultat est fait »),
qui fermerait sans risque le **producteur frais** : un `i8[]` bâti neuf qui ne lit aucun
paramètre. Rien ne calcule ce fait aujourd'hui ; l'essai de preuve de fraîcheur
(`ReturnedStorage`) a été retiré et ne répondait pas à la bonne question. Le receveur est
exactement l'endroit où les deux divergent. Une projection d'un conteneur local rendue à
l'appelant, avec ses octets dans le résultat, ne se ferme pas : toute règle qui élague
l'une élague l'autre (`return l.get(0) ?? ""` sur un conteneur emprunté).

Ce que le repro perd aussi est l'objet `Holder` lui-même : le récupérer demande un
**transfert de champ**, une conception à part.

**Garde** : pas de `ALLOC_BALANCED` sur le repro, qui ne doit pas passer (la rétention y
est correcte). Il faut un échantillon sur un producteur frais, là où le fait est
implémentable ; les trois échantillons d'ownership existants servent de falsificateur :
forcer le verdict « peut nommer un opérande » à `false` sur `i8[]` doit les faire rougir.
> **À reconfirmer :** le nom exact de la fonction de décision n'a pas été trouvé dans
> `collectors.rs` (le verdict est porté par `ExitEscapeCollector`) ; l'entrée d'origine le
> nommait `result_may_name_an_operand`.

**Sévérité** : 🟡 (fuite bornée d'un tampon et d'un objet, jamais de libération fautive
dans l'état actuel).

**Dépendances** : aucune entrée ouverte ; une note dans `collectors.rs` affirme qu'un fait
de dépendance ferme « les cas qui restent » : pour une projection, il n'y a rien à fermer.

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
(la place de registre d'un flux) — > **À reconfirmer :** la page exacte qui décrit
`HandleIndexEscaped` n'a pas été identifiée.

**Repro** : le bloc ci-dessus. `rawHandle()` rend l'index du registre comme un `i64`,
et rien dans le HIR ne suit un nombre : le `Wire` le lit après la sortie de `ask`.
`drop_insertion` retire donc la libération de `inp` (`Withheld::HandleIndexEscaped`).
La rendre à cet endroit ferait reconstruire deux fois la même `Box` si l'index est
recyclé (SIGSEGV, mesuré sur `net/http_loopback_pipelined_two_messages.axle`).

**Ce qui bloque** : le prix est une place de registre par flux, jamais rendue. Le
`Wire` ne porte qu'un nombre, donc la passe n'a aucun nom à suivre. Le correctif est
que le `Wire` porte la propriété : soit un `Wire` qui prend le flux lui-même (`own
SocketInputStream`) et devient le nom suivi, soit un `i64` typé dont la construction
est un transfert que `moved_out` reconnaît. La première n'ajoute aucun fait ; c'est
la voie moins coûteuse.

**Garde** : `crates/6-tools/axle_cli/tests/integration/handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
épingle aujourd'hui que `inp` n'est libéré par personne. Une correction doit faire
passer ce compte à une libération et rester verte sur l'échantillon réseau.
> **À reconfirmer :** le compte exact (un, zéro) est à relire dans le test.

**Sévérité** : 🟢 (une place de registre par flux, fuite bornée, jamais de double
libération).

**Dépendances** : aucune.

### §0.0 — Kernel L0 / couche de faits partagés — résidus ouverts

**Où** : `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncDropKind`,
`of_value`, `abi_discriminant`) ; `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/release_nulling.rs`
(`released_field`, `handed_on_fields`) ; `crates/4-runtime/axle_runtime/src/concurrency/thread/spawn_args.rs`
(`teardown_coro_frame`) ; `crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs`
(`ResultRelease`) ; `crates/0-base/axle_common/src/contract_tests.rs`
(`test_async_drop_kinds_are_a_contiguous_distinct_set`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/drop_table.rs`.

**Docs** : `.claude/docs/concurrency/async-world.md` (« A frame's owned fields are
released on every teardown path, cancel included ») ; `.claude/docs/codegen/lowering/concurrency.md`
(« The teardown descriptor »).

**Repro** : une `async fn` dont la frame porte un champ `T[]` (`malloc<T>(n)`), annulée
pendant une suspension. Le descripteur de teardown ne sait libérer que `string`,
`Shared<T>` et objet possédé (`ASYNC_DROP_STRING` / `_SHARED` / `_OWNED`, plus
`ASYNC_DROP_NONE`) ; `release_nulling::released_field` ne reconnaît pas `FreeArray` /
`DropArray`, donc le walk `handed_on_fields` lit la libération comme une cession et
retire l'entrée : le `T[]` n'est ni décrit ni remis à zéro, et fuit à l'annulation.

**Ce qui bloque** : la correction ne tient pas dans le mot pointeur du descripteur.
Elle demande une marche par élément, la conscience de l'en-tête
(`base = ptr − taille d'en-tête`) et une libération par palier, qu'aucune des trois
primitives runtime ne fait et qu'aucun symbole ne fait (le voisin `HUGE_FREE` veut base
et taille calculées par l'appelant). Forme proposée, sans nouveau symbole : un genre
`ASYNC_DROP_ARRAY` posé par sema sur un champ `FreeArray` / `DropArray`, un thunk
`extern "C"` dont le corps est `lower_free_array_ptr` mis dans le mot `dtor`, et une
arm runtime `if !ptr.is_null() { thunk(ptr) }`. Coût : un discriminant ABI
(CONV-005), une montée de `CURRENT_SCHEMA_VERSION` (le champ est sérialisé), la
reconstruction des quatre staticlibs. **Décision à prendre** : c'est un changement
d'ABI, il attend un go.

Même trou par `of_value` : un `Future<T[]>` au résultat écarté, l'élément d'un `join`,
un `SpawnResult::Discarded` passent par `AsyncDropKind::of_value`, qui rend `None` pour
un tableau. Le même choix les couvre.

**Garde** : `--alloc-stats` ne peut pas être l'oracle — la redirection ne réécrit que le
module utilisateur, donc après correction la libération est faite par le runtime,
non comptée, et le compteur annoncerait une fuite même réparée. Ce qui reste
observable dans le corpus est la moitié « pas de double libération, bonne valeur » ; la
fuite se mesure en RSS sur un gradient d'annulations, hors processus.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; le changement d'ABI est à arbitrer, et touche
`CURRENT_SCHEMA_VERSION` (voir `reference.md`, tripwires §14).

## Exceptions et déroulement

### §226 — Le tampon `message` d'une exception attrapée n'est libéré par personne — et le fermer demande *deux* décisions 🟡

**Où** : `crates/4-runtime/axle_runtime/src/exception/free.rs` (`axle_exception_free`) ;
`crates/4-runtime/axle_runtime/src/exception/payload.rs` (placeholder par thread) ;
`crates/2-sema/axle_sema/src/hir_builder/synth_dtor/owned_string_fields.rs`
(`owned_string_fields`, enum `Wrote`) ;
`crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/dispatch.rs`
(`emit_caught_exception_free`).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`, section « Runtime ABI symbols »
(`symbol::EXCEPTION_FREE` : libère l'objet, ne touche à aucun champ).

**Repro** : `tests/samples/compile_pass/concurrency/async_frame_string_thrown_is_caught_whole.axle`
avec `--alloc-stats` : une allocation, zéro libération.

**Ce qui bloque** : deux bloqueurs, tous deux nécessaires.

1. *Sema : le fait n'existe pas pour cette classe.* Le seul store est `self.message = m`
   sur un paramètre de constructeur emprunté ; `owned_string_fields` rend `Wrote::Borrowed`,
   le champ n'est jamais confirmé possédé, et il n'y a ni destructeur synthétisé ni
   ctor-inline. Couvrir la classe demande de traiter la `string` d'un constructeur
   d'exception comme transférée (paramètre `own`, ou cas dédié). Ce n'est pas local : la
   classe gagne un destructeur, le verdict `moved_out` de l'argument change, et les sites
   `new E(x)` s'y ajoutent. C'est une décision sémantique. Le fait est recalculé deux fois
   (`synth_dtor` et `drop_insertion/field_plan`) et n'est pas porté par le programme, donc
   codegen ne peut pas le lire ; `owned_string_array_fields` est le modèle à persister.

2. *Runtime : les deux provenances ne s'accordent pas en codegen.* Une exception levée par
   le programme possède son tampon ; une exception levée par le runtime pointe dans le
   `MESSAGE_BUF` par thread, qui lui appartient. Le seul discriminant est « ce pointeur
   est-il le placeholder par thread ? », test que seul le runtime sait faire. Une
   libération émise depuis le stamp sema seul libérerait donc le `MESSAGE_BUF` de tout
   `catch` sur un placeholder.

**Forme saine** : persister le fait sur le programme, et router la libération par une
porte runtime (`axle_exception_free_owned_message(ptr, has_owned_message)`, qui garde le
test de placeholder, libère le `message` puis l'objet, et ne fait rien sur le
placeholder). Cela demande un symbole ABI neuf (CONV-005) : décision à prendre.

**Résidus, à dire dans la conception** : un `catch e : Base` qui reçoit un `Derived` dont
le champ propre est possédé manque ce champ (la clé est la classe de la clause) ; une
classe sans stamp ne libère rien. Ce sont des fuites, jamais des libérations fautives.

**Garde** : `ALLOC_BALANCED` sur le sample ci-dessus, pas ajoutable aujourd'hui (1/0, le
marqueur rougirait) ; à ajouter avec la correction, le compte devant alors tomber juste.
Une lecture à corriger au passage : la prose de
`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs` affirme qu'un échantillon
« string » ne peut pas s'équilibrer, alors que la paire du pool de chaînes est dans la
redirection.

**Sévérité** : 🟡 (fuite à chaque levée attrapée, jamais une libération fautive).

**Dépendances** : le fait « champ `string` possédé » est le même que celui qu'exige
`§174` pour un résultat `string` ; aucune entrée ouverte ne le précède.

### §107 — Un `finally` retient ce que le `try` a reçu, même pour une classe qu'aucune clause n'accepte 🟢

```axle
fn boom() : void ! Bang { throw Bang("raised"); }

fn escapes() : i32 ! Bang {
    let buf : i8[] = malloc<i8>(32);
    try {
        boom();                      // aucune clause ne l'accepte
    } catch e : Other {
        return 0;
    } finally {
        buf[1] = buf[0];             // relit `buf` en sortant
    }
    return buf[1] as i32;
}
```

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/unwind_reach.rs`
(`floor_for`, `TryFrame::open`) ; `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/`
(`walker_ops`, qui doit bâtir la liste retenue) ; `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/`
(`emit_unwind_propagation`, `steps::emit`, `emit_failure_exit`, le routage de sortie de frame).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`, section « What a `finally`
withholds, and where the release is owed » (sous « Throw > `finally` ») : elle décrit la
forme du landing pad, un slot de sélection par frame, un store par site levant, un
`switch` au rethrow, et compare la continuation par site (`O(N·(C+1))` blocs contre
`O(C)`). C'est la spec à suivre.

**Repro** : le bloc ci-dessus. `--alloc-stats` donne `frees=0` : le plancher d'un site
levant est le `try` le plus proche qui accepte ce que le site lève
(`unwind_reach::floor_for`), mais un `try` portant un `finally` reçoit toute classe, et
le `finally` relit ce qui est sous le plancher. La libération de `buf` n'est émise nulle
part : le chemin de sortie de frame n'émet aucune décrémentation de local possédé.

**Ce qui bloque** : une libération **par site**, après le dernier `finally` du chemin
(le landing pad de la doc). Deux entrées n'existent que dans `drop_insertion` :
la liste retenue (`[0..floor]`, à bâtir dans `walker_ops`) et le `floor` lui-même, que
`floor_for` calcule mais que l'arête ne porte pas. Codegen les re-dériverait, ce que la
règle du pipeline interdit (CONV-001). La libération retenue n'est due que si
l'exception **quitte la frame** : un rethrow vers un `try` englobant ne la doit pas,
puisque ce handler lit sous son propre plancher. Le sélecteur se consomme donc là où
`rethrow_exception` ne trouve pas de portée englobante.

Une cause écartée, à ne pas rouvrir : séparer le verdict par arête (un `finally` ne
vaudrait `Caught::Anything` que pour le `throw`) ne tient pas. La liste rejouée d'un
site d'appel entre dans la chaîne de dispatch, et le `finally` du `try` quitté
s'exécute après elle ; relâcher le verdict sur cette arête libère le tampon sous un
`finally` qui relit des pages démappées (mesuré, tampon de tier mmap).

**Garde** : `crates/6-tools/axle_cli/tests/integration/unwind_floor_reach.rs::test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts`
épingle aujourd'hui `frees == 0` sur un tampon mmap, fuite délibérée. Après correction
elle doit lire `frees == 1` avec le même code de sortie. Les tests unitaires
`unwind_reach::tests::test_floor_for_a_finally_receives_a_class_no_clause_accepts` et
`test_open_with_a_finally_ignores_what_the_clauses_name` tiennent la forme du plancher.

**Sévérité** : 🟢 (fuite d'un tampon, jamais une libération fautive tant que le plancher
est tenu).

**Dépendances** : aucune entrée ouverte ; la forme est spécifiée dans
`.claude/docs/codegen/lowering/exceptions.md`.

## Concurrence et runtime

### §174 — Le résultat d'une entrée de `Thread` qu'aucune libération ne couvre fuit 🟡

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/launch_result/proofs.rs`
(`CalleeVerdicts::new` / `from_stamps`, qui exclut `SoleOwner`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/returns_fresh.rs`
(`sole_owner_fids`) ; `crates/2-sema/axle_sema/src/hir_analyses/memory/thread_result_release.rs` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/fate.rs`
(`thread_result_walk`).

**Docs** : > **À reconfirmer :** la page qui couvre le résultat d'une entrée de `Thread`
(`HirSpawn::result_release`) n'a pas été identifiée dans `.claude/docs/` ;
`.claude/docs/concurrency/` en porte le contrat de tâche.

**Repro** : une entrée de `Thread` dont le résultat est une `string`, un objet possédé,
un tuple à champs possédés, ou un retour d'alias, dont le résultat n'est libéré par
personne. Le résultat `T[]`, la struct à destructeur et la classe handle du stdlib sont
déjà libérés par le thunk (`HirSpawn::result_release`, `HandedRelease::Handle` avec le
`__release` résolu depuis `HirProgram::stdlib_handle_teardowns`) : ce n'est pas un
résidu.

**Ce qui bloque** : le trou `SoleOwner` pour `string` et objet possédé est réel, car
`CalleeVerdicts::from_stamps` exclut `SoleOwner` ; le chemin *escape* construit déjà
`sole_owner_fids` (`!Unproven`, donc `FreshAlloc` et `SoleOwner`), et le même fait
fermerait ce trou. Les autres formes sont laissées en fuite délibérément, car une
libération fautive serait un double free (`handles::release` reconstruit un `Box`) :
un tuple à champs possédés (aucune arm de `release_of`, `AsyncDropKind::of_value` rend
`None`) ; un retour d'alias `return p;` (provenance `Unproven`, et le refus évite le
double free) ; une entrée par slot de trait ou valeur de fonction (pas de propriétaire
unique résolu, E0748) ; une entrée `async fn` (`CoroCreate` que `launched_hands_over`
refuse).

**Garde** : pas de marqueur `ALLOC_BALANCED`, car le slot du handle est minté et rendu
dans la staticlib que le compteur ne voit pas. Tests existants :
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/tests.rs::test_handover_thread_handle_result_is_walked_by_the_worker`
(`result_release == Some(Handle(_))`) et
`crates/6-tools/axle_cli/tests/integration/launch_result_ir.rs::test_a_thread_handle_result_is_released_by_its_worker`
(le thunk appelle `__release` exactement une fois). Un échantillon `string` ou objet
possédé sous `SoleOwner` reste à écrire.

**Résidu assumé** : l'appel de libération est émis sans poll d'exception post-appel,
comme `dtor::emit`, car le shim `__release` est documenté comme ne levant jamais.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : `§280` (même famille de « fuite par ensemble *must* ») ; `§165`
(handle de tâche = `i64` nu).

### §227 — Les tests d'`axle_stdlib` deadlockent quand le harnais les exécute en parallèle 🟡

**Où** : `crates/5-stdlib/axle_stdlib/native/concurrent/locks.rs` (test
`test_a_waiting_task_holds_the_lock_across_the_owner_release`) ; le pool de carriers
partagé par les tests, `crates/4-runtime/axle_runtime/src/concurrency/` (le pool est
process-wide).

**Docs** : `.claude/docs/concurrency/` (le pool de carriers et la boucle par thread).

**Repro** (borné, sur un binaire de test déjà construit) :
`timeout 75 target/debug/deps/axle_stdlib-<hash>` : rc=143, 151 tests sur 152 rapportés,
le dernier jamais ; `timeout 120 … --test-threads=1` : `ok. 152 passed; 0 failed`. Le
test suspect, lancé seul, passe. Les threads `axle-carrier` et le principal sont parqués
en `futex_do_wait` : c'est un blocage mutuel entre le pool de carriers et le verrou du
test, pas un test lent. Il dépend de l'ordonnancement et ne se déclenche pas à chaque
fois, ce qui le rend pire qu'un échec constant : `cargo test --workspace` pend, donc la CI
aussi, et le verrou de build reste tenu.

**Ce qui bloque** : nommer la ressource qu'un test laisse tenue ou parquée, et que le
suivant attend. Le pool est démarré par un test et partagé par les suivants. Le runtime
connaît déjà la forme : `crates/4-runtime/axle_runtime/src/concurrency/coro/tests.rs`
(`TEST_MUTEX`) sérialise les tests d'un fichier parce que le pool d'offload est
process-wide. La même sérialisation, ou un carrier isolé par test, n'existe pas côté
`axle_stdlib` ; le choix reste à faire.

**Garde** : le binaire de tests d'`axle_stdlib` doit terminer en parallèle dans un temps
borné, qui est le mode par défaut du harnais ; rien ne le tient aujourd'hui.

**Sévérité** : 🟡 (CI qui pend de façon non déterministe, aucun effet sur le compilateur).

**Dépendances** : aucune entrée ouverte.

### §177 — Sur Windows, la pile de contextes d'activation est partagée entre les tâches d'un porteur 🟢

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/x86_64_win64.rs` et
`crates/4-runtime/axle_runtime/src/concurrency/stack/switch/aarch64_win64.rs` (la bascule
de tâche) ; `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/tests.rs`.

**Docs** : `.claude/docs/runtime/modules/concurrency.md` (le substrat à pile, la bascule) ;
> **À reconfirmer :** la mention de `FlsData` et du TIB dans cette page n'a pas été
> vérifiée.

**Repro** : un appelé FFI qui fait `ActivateActCtx`, se suspend (une tâche qui se
parque) avant `DeactivateActCtx`, pendant qu'une autre tâche du même porteur active et
désactive son propre contexte : le cookie de désactivation ne correspond plus
(`STATUS_SXS_*`, exception de désactivation invalide).

**Ce qui bloque** : la bascule échange la pile et les bornes du TIB, pas
`TEB.ActivationContextStackPointer`. Il faut établir l'offset de ce mot dans le TEB
depuis une source qui fait foi (PDB de `ntdll`, `dt ntdll!_TEB`) pour x64 **et** ARM64
avant que les bras de bascule ne l'échangent, et une `ACTIVATION_CONTEXT_STACK` par
tâche. `FlsData` n'est pas échangé, par choix documenté dans l'en-tête de
`x86_64_win64.rs` : une tâche n'est pas une fibre.

**Garde** : un test de bascule Windows qui pose une sentinelle dans ce mot du TEB sur un
contexte et vérifie qu'elle fait l'aller-retour, sur le modèle de
`test_switch_moves_the_tib_with_the_stack_pointer` (`switch/tests.rs`), qui couvre
aujourd'hui les bornes du TIB et non ce mot.

**Sévérité** : 🟢 (Windows seulement, et seulement pour un appelé FFI qui active un
contexte à travers une suspension).

**Dépendances** : aucune entrée ouverte.

## Sema, checks et diagnostics

### §237 — `E0508` est mort dans le pipeline 🟡

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/tracker.rs`
(`Tracker::emit_refcount_imbalance`, E0508) ; `crates/2-sema/axle_sema/src/hir_builder/pipeline/checks_schedule.rs`
(`blocking_checks`, la table ordonnée) ; `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/mod.rs`
(test `refcount_imbalance_emits_e0508`).

**Docs** : `.claude/docs/sema/pipeline/overview.md`, section « The blocking-check schedule »
(montre l'ordre réel) ; `.claude/docs/errors/` (le catalogue E0508).

**Repro** : aucun programme source ne déclenche E0508. Le test
`refcount_imbalance_emits_e0508` le prouve sur un HIR construit à la main (deux
`__retain`, un `__release`), donc sur le modèle, pas sur le pipeline.

**Ce qui bloque** : `emit_refcount_imbalance` ne compte que les nœuds `RefcountInc` /
`RefcountDec`, insérés par `refcount_balance` et `drop_insertion`. Or `ownership::check`,
seul appelant du tracker, est la première ligne de la table des checks bloquants
(`checks_schedule.rs`, `blocking_checks`), et ces deux passes viennent après. Les
compteurs sont donc vides pour toute fonction et `r != d` ne peut pas tenir : le code
est vivant dans le catalogue et mort dans le pipeline.

**À trancher** : réordonner (`ownership::check` après `refcount_balance` et
`drop_insertion`), en mesurant ce que le check se met à refuser puisqu'il n'a jamais
tourné ; ou retirer le code et son émission comme vestige. Le choix est une décision de
conception, pas un correctif local. `sema/pipeline/overview.md` montre aujourd'hui
`ownership::check` avant `refcount_balance` / `drop_insertion` sans dire que E0508 y est
inatteignable.

**Garde** : une fixture `compile_fail` E0508 ne peut exister qu'après la décision ; le
test HIR construit ne suffit pas, il ne prouve que l'accord avec le modèle.

**Sévérité** : 🟡 (un diagnostic du catalogue ne peut jamais être émis ; aucune
miscompilation).

**Dépendances** : aucune entrée ouverte ; la décision touche la table de `checks_schedule.rs`
et son `EXPECTED_ORDER` (test du même fichier).

### §282 — Un refus de nom de bibliothèque est re-décidé par chaque pré-passe 🟡

`type_declarations` prend **une fois** le verdict « ce nom est refusé » (E0003 : une
classe de l'utilisateur qui reprend un nom de la bibliothèque). Les pré-passes
`method_tables`, `preregister_signatures` (`on_class` / `on_struct`) et
`field_layouts` appellent ensuite `lookup_type(name)`, qui rend l'id **de la
bibliothèque** pour un nom refusé : la table de méthodes de l'utilisateur est
installée sur la classe de la bibliothèque. E0003 arrête le programme, donc l'effet
est des diagnostics en cascade ; le prochain appelant n'aura pas cette chance.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/tables/signatures.rs`
(`NamingCache::class_method_fids`, qui résout l'id par `lookup_type` sans garde),
`crates/2-sema/axle_sema/src/hir_builder/tables/names.rs` (`type_name_refused`,
`lookup_type`), `crates/2-sema/axle_sema/src/hir_builder/ctx/type_declarations.rs`
(`declared_type_id`, seul lecteur qui applique le refus), appelé uniquement par
`passes/lower_decls.rs`.

**Docs** : `.claude/docs/sema/pipeline/pre-passes.md` (`preregister_method_tables`).

**Repro** : `class Console { pub fn x(self) : i32 { return 1; } }` — lire les
diagnostics après E0003. > **À reconfirmer :** l'effet exact (table installée sur
l'id de la bibliothèque) n'a pas été observé à l'exécution ; il se lit dans le code.

**Ce qui bloque** : rien de structurel. Le correctif local consiste à faire passer
les pré-passes par `declared_type_id` (ou à garder `class_method_fids` par
`type_name_refused`). Aucun échantillon ni test ne couvre aujourd'hui la table de
méthodes d'un id de bibliothèque après un refus : `a_declaration_under_a_library_class_name_reserves_nothing`
(`invariants.rs`) ne vérifie que la réservation d'id.

**Garde** : à écrire — un test sema vérifiant que la table de méthodes de l'id de la
bibliothèque est inchangée après un refus.

**Sévérité** : 🟡 (une table de méthodes installée sur une classe de bibliothèque
peut changer la résolution d'appels de la bibliothèque, pas seulement ajouter des
diagnostics en cascade).

**Dépendances** : —

### §284 — Un nom de prélude déclaré par une crate le masque pour toutes les autres 🟡

**Où** : `crates/2-sema/axle_sema/src/hir_builder/pipeline/front.rs`
(`declared_type_names`, l'ensemble sur toutes les crates) ;
`crates/2-sema/axle_sema/src/hir_builder/ctx/type_declarations.rs`
(`set_declared_types`, seul écrivain de `declared_types` ; `owns_prelude_type`, seul
lecteur, appelé par `synthesis::synthesize_prelude`).

**Docs** : `.claude/docs/sema/lowering/stdlib-class-synthesis.md` (§ « A name the
program declares itself ») ; `.claude/docs/stdlib/surface-convention.md` (§ « The prelude
gate »).

**Repro** : un workspace de deux crates, la dépendance déclarant `class Console`, le
binaire utilisant le `Console` du prélude : le `Console` du prélude n'est pas matérialisé
dans le binaire, car le nom est « déclaré par le programme ». > **À reconfirmer :**
l'échec à l'exécution n'a pas été rejoué ; le mécanisme se lit dans `owns_prelude_type`.

**Ce qui bloque** : l'ensemble est global *délibérément* d'après le commentaire de
`set_declared_types` et la page de synthèse (« a program declaring one of those names
competes with a class it never asked for »). L'entrée demande l'inverse : que la
déclaration d'une crate masque le prélude dans *sa* vue seulement. Ce n'est pas un
correctif local : il faut arbitrer si le nom réservé est par programme ou par crate, puis
écrire la vue par crate sans sauter la matérialisation unique du prélude. La décision de
conception vient avant le code.

**Garde** : un test d'intégration à deux crates (dépendance qui déclare `Console`,
binaire qui utilise le prélude) ; à écrire, et à faire rougir sur le comportement
actuel.

**Sévérité** : 🟡 (un programme valide ne compile pas selon la crate qui le lit).

**Dépendances** : aucune entrée ouverte ; la décision de portée des noms (par programme
ou par crate) précède le code.

## Parseur, front-end et documentation

### §283 — Un refus nommé survit à la spéculation à un seul des sept sites 🟡

`Parser::with_speculation` garde les erreurs *signposted* d'un essai qui échoue
sur une erreur signposted, mais seul `parse_paren_or_tuple_or_lambda` agit sur
l'`Err` rendu. Les autres appelants (`for … of` ×3 dans `statements/loops.rs`,
`prefix.rs`, `expressions/mod.rs`, `annotations.rs`) font `if let Ok` et
retombent sur la branche suivante : la faute nommée est gardée **et** la branche
de repli ajoute son « expected ».

**Repro** : un `?` en position de propagation dans le corps d'un `for x of xs { … }`.

**Où** : `crates/1-frontend/axle_parser/src/parser/recovery.rs` (`Parser::with_speculation`,
qui ne rejette une erreur signposted que pour l'appelant qui agit sur l'`Err`),
`crates/1-frontend/axle_parser/src/expressions/lambda.rs` (`parse_paren_or_tuple_or_lambda`,
le seul site correct), `crates/1-frontend/axle_parser/src/statements/loops.rs`
(`parse_for_or_foreach`, trois essais `if let Ok`), et `prefix.rs`, `expressions/mod.rs`,
`annotations.rs`.

**Docs** : > **À reconfirmer :** aucune page de `.claude/docs/` n'a été identifiée pour la
spéculation du parseur ; la doc est dans `crates/1-frontend/axle_parser/src/parser/recovery.rs`.

**Repro** : un `?` en position de propagation dans le corps de `for x of xs { … }`.
> **À reconfirmer :** le diagnostic exact (nom de l'opérateur suivi d'un « expected »
> de repli) n'a pas été observé à l'exécution.

**Ce qui bloque** : un type `Speculation::{NoFit, Refused(e)}` que l'appelant ne peut
pas ignorer, à mesurer contre `a < b > (c)` (où un repli reste légitime) avant de le
généraliser. Le test `test_parse_question_in_a_lambda_body_names_the_operator`
(`crates/1-frontend/axle_parser/src/parser/tests.rs`) tient le seul site correct.

**Garde** : un test de parseur comptant les erreurs sur le repro — à écrire.

**Sévérité** : 🟡 (diagnostic trompeur, pas de faute de compilation).

**Dépendances** : —

### §281 — Deux trous que la revue du langage a laissés ouverts 🟢

**Où** : `crates/6-tools/axle_cli/tests/integration/doc_blocks.rs` (fichier non suivi
dans l'arbre de travail, en cours d'écriture : il vise les blocs ` ```axle ` de
`docs/src/`) ; `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`) ;
`crates/1-frontend/axle_lexer/src/token.rs` (les variantes `#[token(…)]`) ;
`crates/1-frontend/axle_parser/src/parser/tests.rs`
(`test_expect_identifier_accepts_contextual_keywords_with_lexer_spelling`, qui montre
que quelques mots sont déjà acceptés comme identifiants à des places précises).

**Docs** : `.claude/docs/overview/doc-integrity.md` (ce que `axle_doccheck` résout, et
ce qu'il ne résout pas) ; `docs/src/` (la page de visite promet que les exemples
« compile as-is »).

**Repro** :
- *Exemples de doc* : un bloc `fn main` de `docs/src/` qui cesse de compiler ne fait
  rougir aucun gate, puisque `axle_doccheck` résout liens, ancres et chemins cités,
  jamais le code. > **À reconfirmer :** le fichier `doc_blocks.rs` non suivi est
  précisément ce passage ; il n'a pas été exécuté ici, et sa branche dans
  `test_watchdogs` / la suite n'a pas été vérifiée.
- *Mots réservés* : `of`, `malloc`, `free`, `type`, `drop` sont refusés comme
  identifiants dès le lexer (`KEYWORDS`, chaque mot est un jeton propre, jamais
  `Identifier`), alors que la grammaire ne réclame pas chacun à toutes ces places.
  > **À reconfirmer :** l'appartenance exacte de chacun de ces cinq mots à `KEYWORDS`
  > n'a pas été relue ligne à ligne.

**Ce qui bloque** : pour les exemples, rien de structurel — il faut extraire les blocs
des pages et les compiler, ce que `doc_blocks.rs` tente, et décider si un bloc
volontairement incorrect doit pouvoir être marqué. Pour les mots, chaque retrait de
`KEYWORDS` doit être justifié production par production dans la grammaire : aucun
retrait n'est sûr sans cette relecture. Le second volet est un changement de syntaxe
visible (CONV-035 : `docs/` et CHANGELOG s'y rattachent).

**Garde** : un bloc `fn main` par page de `docs/src/` compilé par le corpus
(`doc_blocks.rs`, à faire passer rouge sur un bloc cassé) ; un mot réservé qui
n'apparaît dans aucune production de la grammaire qui le refuse, à écrire.

**Sévérité** : 🟢 (qualité de la documentation et de la surface, aucune faute de
compilation ni de mémoire).

**Dépendances** : `§53` (aucun gate ne compile les blocs ` ```axle ` de `docs/`, même
trou côté gate) ; `§252` (mot réservé partout, diagnostic muet).
