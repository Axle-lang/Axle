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
| `§390` | Les closures sont classées « non-aliasing » dans `aliased_operands` — demande de vérification | 🟢 | sema · drop_insertion · reclaim |
| `§391` | Le cache de spill d'argument tableau est clé sur `HirNodeId` : un sous-arbre cloné peut relire un spill périmé | 🟢 | codegen · args |
| `§402` | Le scoring d'overload classe « Exact » un argument `Nullable<C>` contre un paramètre `C` non-nullable | 🟢 | sema · overload |
| `§403` | Overload de méthode : les candidats `Widened` sont à égalité et le premier déclaré gagne, sans ambiguïté | 🟢 | sema · overload |
| `§404` | `throw make();` produit deux E0005 pour une seule cause | 🟢 | sema · diagnostics |
| `§405` | `exception-and-return.md` promet un E0001 narrowing que le code n'émet pas | 🟢 | docs · sema |
| `§414` | TLS : tous les échecs indistinguables, timeout négatif non spécifié | 🟢 | tls |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | 🟢 | stdlib · macros |
| `§420` | Les cinq classes io tiennent un `FILE*` sans déclarer `__release` : fuite de fd au dernier drop | 🟡 | stdlib · io |
| `§432` | Deux doc-intros de passes promettent ce que le code refuse | 🟢 | docs · sema |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | 🟡 | sema + codegen · generics × unwind |
| `§435` | Un launch refusé laisse les raises co-owned orphelins et le bloc d'args fui | 🟡 | codegen + runtime · spawn |
| `§441` | Upsert : la fusion ne rapproche pas les `throws` des rôles émis — faux E0005 sur un programme correct | 🟢 | sema · idioms |
| `§445` | L'ordre des cleanups sur l'arête break/continue contredit la propriété de `cleanup_chain` | 🟢 | codegen · cleanups |
| `§446` | Aucun garde codegen contre deux entrées de teardown au même champ de frame | 🟢 | codegen · async |
| `§448` | `tail_is_statically_empty` : l'arithmétique du commentaire se trompe sur le span inclusif | 🟢 | docs · sema |

## Fuites et libérations de mémoire

### §420 — Les cinq classes io tiennent un `FILE*` sans déclarer `__release` : fuite de fd au dernier drop 🟡

Le codegen appelle la native `__release` d'une classe handle au dernier drop,
et sema n'enregistre un teardown que depuis une déclaration `__release`. Les
cinq classes handle de net et toutes celles de concurrent la déclarent (le
drop ferme le descripteur) ; les cinq classes io (`FileInputStream`,
`FileOutputStream`, `BufferedReader`, `BufferedWriter`, `PrintWriter`) non :
leur `handle` est un `FILE*` libc brut et le fichier ne contient aucun
`__release`. Un objet abandonné sans `close()` garde le fd ouvert jusqu'à
`exit` — un serveur qui ouvre des fichiers en boucle épuise sa table de
descripteurs.

**Où** : `crates/5-stdlib/axle_stdlib/axle/io/io.axle` (les cinq classes handle, aucun `__release`), contre `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs` (le stamp ne naît que d'une déclaration).

**Docs** : `.claude/docs/stdlib/io.md` (le contrat manuel « defer closes »)
contre `.claude/docs/stdlib/net.md` (le drop ferme).

**Repro** : boucle `let r : BufferedReader = BufferedReader::open(p);` sans `close()`, `r` sortant de portée — fds en croissance monotone.

**Ce qui bloque** : rien mécaniquement — déclarer `__release` (fclose si
`handle != 0`) sur les cinq classes réutilise le mécanisme existant, zéro
changement de runtime. La question est la politique doc : io garde son contrat
manuel et le filet vient en plus.

**Garde** : un test de surface « drop sans close » par classe.

**Sévérité** : 🟡 (fuite de descripteur).

**Dépendances** : aucune.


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

### §404 — `throw make();` produit deux E0005 pour une seule cause 🟢

Sur `throw e` où `e` est un appel : le bras `Throw` appelle `check_throw` (E0005
si le type lancé n'est ni attrapé ni déclaré), puis la marche redescend dans
l'expression, où le bras `Call` charge à nouveau le `!` du callee (E0005, même
couverture, même verdict) — deux diagnostics à deux spans pour le même fait.
Un `throw x;` non-appel n'en produit qu'un : la duplication est spécifique à
la forme appel.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/exceptions/exception_check.rs` (bras `Throw` et bras `Call`).

**Docs** : `.claude/docs/sema/checks/exception-and-return.md`.

**Repro** : `fn make() : MyErr ! MyErr …` puis `fn f() { throw make(); }` —
deux E0005.

**Ce qui bloque** : rien mécaniquement — le bras `Throw` marque l'expression
appelée comme déjà chargée (le marqueur que la marche d'expression lit), ou le
bras `Call` saute un opérande déjà couvert par un `throw` englobant.

**Garde** : un test de diagnostic : le repro produit exactement un E0005.

**Sévérité** : 🟢 (qualité de diagnostic — double émission).

**Dépendances** : aucune.

### §405 — `exception-and-return.md` promet un E0001 narrowing que le code n'émet pas 🟢

Le doc affirme que `return 42 as i64;` dans une fonction `: i32` donne « E0001
narrowing ». Le code réel : `AssignContext::Return` accepte tout couple
numérique de même signedness, et `return_widening` enveloppe le `return` dans
un `Cast` de troncature — aucune erreur. `typing/assignability.md` décrit
correctement ce relâchement : c'est `exception-and-return.md` qui est
obsolète. Un lecteur qui s'y fie cherche un diagnostic qui n'existe pas.

**Où** : `.claude/docs/sema/checks/exception-and-return.md` (section return), contre `crates/2-sema/axle_sema/src/assignability/rules.rs` (bras `Return`) et `hir_passes/numeric/return_widening.rs`.

**Docs** : `.claude/docs/sema/checks/exception-and-return.md`,
`.claude/docs/sema/typing/assignability.md`.

**Ce qui bloque** : rien — la page se corrige en un paragraphe, dans le commit
qui la corrige.

**Garde** : `axle_doccheck` ne compare pas une page au comportement ; la garde
est le test de diagnostic existant sur le return numérique (il verrouille
l'acceptation).

**Sévérité** : 🟢 (doc interne contredite par le code).

**Dépendances** : aucune.

*Les quatre probes ouverts par la passe 2 sont tranchés ici : le probe 1 devient
le poll absent (corrigé depuis), le probe 2 est clos sans finding (la promesse de couverture
de `HandleOrigins::minters` est tenue — les formes Index/TupleInit/Ternary/Match
sont parcourues à toute profondeur), les probes 3 et 4 sont le double free du
binder (corrigé depuis) et le cast `Nullable as ptr`.

### §402 — Le scoring d'overload classe « Exact » un argument `Nullable<C>` contre un paramètre `C` non-nullable 🟢

`types_compatible` décide du tier `Exact` via `peel_class_id()` des deux côtés
— et `peel_class_id` démonte `Nullable` (ainsi que les wrappers de pointeur).
Un argument `Nullable<C>` contre un paramètre `C` non-nullable : les deux
peèlent vers `C`, le score est `ArgMatch::Exact`. Quand deux overloads de même
nom ne se distinguent que par la nullabilité, `min_by_key` garde le premier
déclaré et l'argument va vers un callee que la vérification de signature
rejette ensuite (E0001), alors qu'un match exact existait.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/args/resolution.rs` (`types_compatible`), `crates/0-base/axle_hir/src/ty/peel.rs` (`peel_class_id`).

**Docs** : `.claude/docs/sema/typing/assignability.md`.

**Repro** : `fn f(x : C) : i32 …` et `fn f(x : C?) : i32 …`, appel `f(c)` avec
`let c : C? = null` — le callee non-nullable est choisi.

**Ce qui bloque** : le scoring doit décider sur le type entier, pas sur le
peeled : soit un second niveau de score (nullabilité, tier pointeur) sous
l'exactitude, soit le peeled devient le contrat documenté et le diagnostic
E0001 l'énonce.

**Garde** : un `compile_fail` du repro ci-dessus, et son inverse — le match
exact nullable doit être choisi.

**Sévérité** : 🟢 (résolution fausse, refus à tort avec diagnostic).

**Dépendances** : §403 (pas de détection d’ambiguïté — le même fichier, autre
défaut).

### §403 — Overload de méthode : les candidats `Widened` sont à égalité et le premier déclaré gagne, sans ambiguïté 🟢

Le score n'a que deux niveaux (Exact < Widened) ; tous les candidats qui
n'atteignent l'argument que par widening sont à égalité et `min_by_key` garde
le premier déclaré. Le widening accepté au tier `CallArgument` est large
(`i32→f64` comme `i64→f32`) : avec `f(i64)` et `f(f64)` et un argument `i32`,
l'ordre de déclaration décide en silence. Le même programme au niveau
constructeur est refusé `E0774 Ambiguous` — deux politiques pour la même
question. Le commentaire de `resolve_method` décrit en plus une résolution
« first overload wins » pour constructeurs et `super(args)`, qui passe en
réalité par `choose_ctor` avec détection d'ambiguïté.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/args/resolution.rs` (le scoring, et le commentaire de `resolve_method`), contraste `expr/mem/ctor_check.rs` (`choose_ctor`, E0774).

**Docs** : `.claude/docs/sema/typing/assignability.md`.

**Repro** : `fn f(x : f64)` et `fn f(x : i64)` dans une classe, appel `a.f(1)`
— `f(f64)` est choisi, silencieusement.

**Ce qui bloque** : adopter la politique du constructeur (refuser
l'ambiguïté widened-vs-widened) est un changement de surface — des programmes
qui compilent aujourd'hui par ordre de déclaration seraient refusés. C'est
CONV-035 (docs + CHANGELOG) s'il est tranché ; à défaut, l'ordre de
déclaration doit être documenté comme la règle.

**Garde** : un `compile_fail` du repro ci-dessus (si E0774 est étendu), ou le
test qui verrouille « premier déclaré » comme règle documentée.

**Sévérité** : 🟢 (résolution fausse silencieuse / spécification absente).

**Dépendances** : §5.12.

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

## Stdlib, runtime et surface

## #glm — audit GLM (2026-11-01)

*Passe d'audit menée en dehors des campagnes précédentes. Les entrées dont le
mécanisme a été **vérifié** — code relu et, quand il se reproduit, repro rejoué
sur `target/release/axle.exe` — ont été promues dans le corps du fichier, à leur
famille, en gardant leur `§`. Restent ici celles dont le mécanisme n'a pas été
rejoué.*

### §390 — Les closures sont classées « non-aliasing » dans `aliased_operands` — demande de vérification 🟢

> **À reconfirmer :** le mécanisme est lu dans le code ; la sémantique de
> capture ne l'est pas encore. C'est une demande de vérification, pas un repro
> démontré.

`HirExprKind::Lambda | Closure | EnvCapture` sont dans l'arm « aucun opérande
n'atterrit en position d'aliasing » d'`aliased_operands`. Les deux étages du
reclaim s'appuient sur cette table pour déclarer un local « uniquely owned » et
libérer sa valeur déplacée. Si une capture par référence (ou par valeur sans
refcount) n'est pas couverte ailleurs — `borrow_escape`, ou la copie de l'env
de closure avec comptage — un local capturé puis réaffecté serait reclaimé sous
une closure vivante.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/reclaim/aliasing.rs` (arm des expressions non-aliasing).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`,
`.claude/docs/memory/ownership/escape-analysis.md`.

**Ce qui bloque** : trancher la sémantique de capture : une closure qui capture
un local lui survit-elle, et quel mécanisme libère la capture ? Si la réponse
est « capture = déplacement compté », l'arm est correct et l'entrée se ferme
avec ce fait écrit dans le doc du module.

**Garde** : à écrire après vérification — un sample où une closure capturant un
local lui survit, sous `ALLOC_BALANCED`.

**Sévérité** : 🟢 (potentiellement un use-after-free ; non confirmé).

**Dépendances** : aucune.

### §391 — Le cache de spill d'argument tableau est clé sur `HirNodeId` : un sous-arbre cloné peut relire un spill périmé 🟢

> **À reconfirmer :** la fenêtre demande deux occurrences du même id dans le
> même bloc avec un store intermédiaire sur un opérande — non reproduite.

Le cache de spill répond à la seconde occurrence d'un `HirNodeId` par le spill
de la première. Le commentaire admet qu'« un transform peut cloner un
sous-arbre sans fresh `HirNodeId`s » ; si entre les deux occurrences un local
alimentant l'expression a été réécrit, la seconde occurrence lit le tampon de
la première. C'est la classe de défaut documentée : une map clé par
`HirNodeId` est couplée à chaque passe qui re-matérialise un nœud.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cache/cache_api_array_spill.rs`.

**Docs** : `.claude/docs/codegen/lowering/calls.md`.

**Ce qui bloquerait un vrai repro** : identifier une transform qui
re-matérialise un nœud d'argument dans le même bloc (les passes de `hir_passes`
qui clonent) et un local réécrit entre les deux occurrences.

**Garde** : à écrire avec le repro.

**Sévérité** : 🟢 (miscompile dans une fenêtre étroite ; non confirmée).

**Dépendances** : aucune.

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

### §432 — Deux doc-intros de passes promettent ce que le code refuse 🟢

Deux intros de module décrivent la passe à un stade antérieur du code :
`field_len` promet « a lambda keeps `Header` » alors que les lambdas sont
hoistées en fonctions et **sont** estampées `Const(n)` ; `licm` annonce que
`is_hoistable_load` admet `arr[k]` / `*p` alors que l'invariance et deux tests
verrouillent leur refus (« both can trap »). Même nid : une intro pas reprise
quand la surface s'est restreinte.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/length/field_len/mod.rs`, `crates/2-sema/axle_sema/src/hir_passes/loops/licm/mod.rs` (l'intro et `HoistRules::admits`).

**Docs** : `.claude/docs/sema/analyses/lowering-stamps/bounds-and-length.md`,
`.claude/docs/sema/analyses/lowering-stamps.md` (les rangées « known gap » qui
décrivent un trou inexistant).

**Garde** : la réécriture des phrases ; un test assertant le stamp dans un corps
hoisté de lambda verrouille le fait corrigé.

**Sévérité** : 🟢 (doc interne mensongère, dans le sens « moins d'élisions »).

**Dépendances** : §426 (la prémisse lambdas-hoistées, dont ces pages portent
l'autre face).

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

### §441 — Upsert : la fusion ne rapproche pas les `throws` des rôles émis — faux E0005 sur un programme correct 🟢

`shape::is_callable` vérifie arité, types, type de retour et « indexe avec le
paramètre slot » — pas le jeu de `throws`. La fusion remplace l'appel source à
`lookup` (dont le programme s'est acquitté des obligations) par des appels à
`probe`/`slot_read`/`slot_write`, émis avec `effect: Default`. Or
`exception_check` dérive les jets du callee résolu : si le conteneur déclare
`probe : … ! Foo` là où `getOrDefault` ne jetait pas, le programme source —
qui n'a jamais appelé `probe` — est refusé E0005 à la fusion. Le conteneur
stdlib ne déclare pas de jets sur ses rôles, ce qui masque le trou dans les
tests existants.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/idioms/upsert_idiom/shape.rs`, `roles.rs`.

**Docs** : `.claude/docs/sema/transforms/` (la page de l'idiome), `@throws`.

**Repro** : un conteneur utilisateur déclare les cinq rôles `@upsert` avec
`probe ! Foo` et `lookup` sans jets ; un appelant sans `! Foo` du compteur
compile en source, échoue après fusion.

**Garde** : un test de conteneur à rôles jetant sur `probe` — fusion déclinée
ou programme accepté, aujourd'hui E0005.

**Sévérité** : 🟢 (refus à tort, avec diagnostic).

**Dépendances** : §298.

### §445 — L'ordre des cleanups sur l'arête break/continue contredit la propriété de `cleanup_chain` 🟢

`cleanup_chain.rs` pose la propriété fondatrice : « two exits run it and must
agree … a property of this list, not of two call sites keeping their orders
equal ». Or `unwind_to_loop_edge` (break/continue) ne passe pas par la liste :
il émet les frees de strings FFI **avant** les cleanups/sync-unlock, l'ordre
inverse de `STEPS`, avec sa propre justification. Les deux rationales sont
défendables et aucun des deux n'est un miscompile, mais la « propriété de la
liste » n'en est pas une — le break est un troisième exit que la liste ne
couvre pas, et toute nouvelle étape ajoutée à `STEPS` héritera du désaccord.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/break_continue.rs`, contre `ctx/cleanup_chain.rs` et `steps.rs`.

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`.

**Garde** : faire de `unwind_to_loop_edge` un consommateur de la même liste
(avec le floor), ou corriger le doc de `cleanup_chain.rs` pour nommer trois
exits et les deux ordres délibérés.

**Sévérité** : 🟢 (doc de contrat contredite par un site).

**Dépendances** : §342 (les cleanups d'unwind, autre fenêtre).

### §446 — Aucun garde codegen contre deux entrées de teardown au même champ de frame 🟢

> **À reconfirmer :** impossible par construction aujourd'hui (sema déduplique
> par champ avec refus, un champ ne peut pas être value-owned et array-owned) —
> la même asymétrie que le refus de `permute` : deux des trois refus voisins
> existent, le troisième non.

`DropEntry::of_frame` concatène `async_frame_drops` et `async_array_drops` ;
`drop_table::define` refuse un offset hors range et l'offset 0, mais pas un
doublon de champ — deux entrées au même `byte_offset` seraient toutes deux
relâchées par `teardown_coro_frame` à chaque teardown, un double free
systématique.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/coro_create.rs` (`DropEntry::of_frame`), `drop_table.rs`.

**Garde** : un `HashSet<u32>` des champs dans `define`, refus typé ; un test
sema↔codegen croisant `one_per_field` values/arrays.

**Sévérité** : 🟢 (garde asymétrique sur un impossible par construction).

**Dépendances** : §0.0 (les autres défaillances de teardown).

### §448 — `tail_is_statically_empty` : l'arithmétique du commentaire se trompe sur le span inclusif 🟢

Le commentaire conclut « `n_vec == hi` » pour un tail vide ; pour un span
inclusif, `build_n_vec` calcule `n_vec = lo + count` = `hi + 1` (count =
hi−lo+1) et le tail émis est `n_vec..=hi` — le **test** du code (`count %
lanes == 0`) est correct pour les deux inclusivités, c'est la justification
écrite qui est fausse : exactement le genre d'arithmétique de commentaire
qu'un futur remanieur copierait dans un prédicat.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/legality.rs` (`tail_is_statically_empty`).

**Garde** : corriger la phrase — « `n_vec` dépasse `hi` (exclusif) ou vaut
`hi+1` (inclusif), le range résiduel est vide ».

**Sévérité** : 🟢 (commentaire arithmétiquement faux).

**Dépendances** : aucune.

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
| `§344` | ouvert, non rejoué | La passe n'a pas de notion de résultat-projection (`own_arg_temps.rs` : un champ lu « nomme un stockage que son conteneur possède », test `test_owes_release_refuses_a_field_projection`). Mon essai (`take()` suivi de `free(b)`) double-libère parce que `h` libère déjà le tampon : il ne reproduit pas la fuite du receveur. |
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
