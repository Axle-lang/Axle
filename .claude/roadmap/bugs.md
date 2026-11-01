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
| `§380` | La condition d'une boucle est hors du fixpoint du lattice de propriété : un use-after-consume est accepté | 🟡 | sema · ownership flow |
| `§461` | Transférer un payload d'enum hors de son scruté est refusé, pas déplacé | 🟡 | sema · ownership flow |
| `§383` | Les bras `catch` repartent de l'état pré-`try` : une consommation faite dans le `try` est invisible du handler | 🟢 | sema · ownership flow |
| `§384` | `FieldStoreRule::Constructor` clé `(classe, champ)` sans identité de récepteur : fuite de la valeur déplacée d'un autre objet | 🟢 | sema · drop_insertion · fields |
| `§459` | Une écriture dans un champ inliné du parent n'invalide pas son cache de load | 🟢 | codegen · load caches |
| `§385` | Le doc de `HashMap.getOrDefault` affirme que `get` lève, `get` retourne `null` | 🟢 | stdlib · collections |
| `§458` | `print` d'une `string` à NUL intérieur s'arrête au NUL | 🟢 | runtime · ffi |
| `§386` | `__axle_tls_read` retourne `0` à la fois pour EOF et pour des arguments invalides | 🟢 | tls |
| `§387` | `printf` : une directive sans argument est silencieusement avalée | 🟢 | runtime · ffi |
| `§388` | `size()` tronque en `i32` sur les trois collections | 🟢 | stdlib · collections |
| `§389` | Le durcissement FFI des flux est asymétrique : lecture bornée à 64 Ko, écriture non bornée | 🟢 | stdlib · net |
| `§390` | Les closures sont classées « non-aliasing » dans `aliased_operands` — demande de vérification | 🟢 | sema · drop_insertion · reclaim |
| `§391` | Le cache de spill d'argument tableau est clé sur `HirNodeId` : un sous-arbre cloné peut relire un spill périmé | 🟢 | codegen · args |
| `§402` | Le scoring d'overload classe « Exact » un argument `Nullable<C>` contre un paramètre `C` non-nullable | 🟢 | sema · overload |
| `§403` | Overload de méthode : les candidats `Widened` sont à égalité et le premier déclaré gagne, sans ambiguïté | 🟢 | sema · overload |
| `§404` | `throw make();` produit deux E0005 pour une seule cause | 🟢 | sema · diagnostics |
| `§405` | `exception-and-return.md` promet un E0001 narrowing que le code n'émet pas | 🟢 | docs · sema |
| `§406` | `jsonValidate` : récursion mutuelle sans garde de profondeur → stack overflow sur entrée non fiable | 🟡 | stdlib · json |
| `§408` | branch-outline perd l'écriture d'un local externe jamais lu dans la région | 🟡 | sema · branch_outline |
| `§409` | `union_storage` plafonne l'alignement à 8 : payload d'enum vectoriel sous-aligné | 🟢 | codegen · layout |
| `§410` | Or-patterns : les payloads des branches suivantes sont chargés même après un match antérieur | 🟢 | codegen · match |
| `§412` | `Random.nextRangeI32/I64` sort de l'intervalle demandé pour les grandes plages | 🟢 | stdlib · random |
| `§413` | `parseBool` accepte des orthographes non documentées (`"1"`, `"yes"`, `"no"`) | 🟢 | stdlib · text |
| `§414` | TLS : tous les échecs indistinguables, `port as u16` wrappé, timeout négatif non spécifié | 🟢 | tls |
| `§415` | `LocalDateTime.plusDays` wrappe alors que la politique documentée du module temps est la saturation | 🟢 | stdlib · datetime |
| `§416` | `parseIso8601` accepte un point décimal sans aucun chiffre | 🟢 | stdlib · datetime |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | 🟢 | stdlib · macros |
| `§420` | Les cinq classes io tiennent un `FILE*` sans déclarer `__release` : fuite de fd au dernier drop | 🟡 | stdlib · io |
| `§422` | `SubProcess.getStdout` / `getStderr` : un NUL écrit par l'enfant lève l'exception non déclarée | 🟢 | stdlib · subprocess |
| `§423` | `readAsync` : un 0x00 envoyé par le pair lève `ILLEGAL_ARGUMENT` (classe non déclarée) depuis le poller | 🟢 | stdlib · net async |
| `§424` | `port as u16` sans garde sur `Socket` et `ServerSocket` : -1 devient 65535, 65536 devient 0 | 🟢 | stdlib · net |
| `§425` | `parseF64` accepte `inf`/`NaN` et convertit l'overflow en infini | 🟢 | stdlib · text |
| `§427` | `Nullable<T> as ptr` est classé Reinterpret sur la foi d'un commentaire faux : erreur interne sur un programme accepté | 🟢 | sema + codegen · casts |
| `§428` | `tail` marqué sur un appel may_throw dont la poll/unwind-arm relit ensuite le frame du caller | 🟢 | codegen · tail calls |
| `§429` | `FrameLengths` estampe `Const` sans re-vérifier `rebound`, contrairement au chemin voisin `Complete` | 🟢 | sema · length |
| `§430` | Le code de sortie Windows d'un enfant mort par faute rend un `i32` négatif, incohérent avec unix | 🟢 | stdlib · subprocess |
| `§431` | `CountDownLatch` construit avec un compte négatif naît ouvert, sans doc | 🟢 | runtime · concurrent |
| `§432` | Deux doc-intros de passes promettent ce que le code refuse | 🟢 | docs · sema |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | 🟡 | sema + codegen · generics × unwind |
| `§435` | Un launch refusé laisse les raises co-owned orphelins et le bloc d'args fui | 🟡 | codegen + runtime · spawn |
| `§436` | Upsert : une affectation imbriquée dans la valeur d'update échappe à `mentions_local` — la fusion peut insérer sous une clé périmée | 🟡 | sema · idioms |
| `§437` | Fission : une écriture d'un énoncé voisin sur un local lu par la borne ou la valeur de remplissage rend le bulk op faux | 🟡 | sema · idioms |
| `§438` | `CallSites` ne réécrit pas les appels async qui vivent dans les listes d'unwind-cleanup | 🟢 | sema · async_lowering |
| `§439` | Un appel de méthode async dispatché par trait ne devient jamais un `CoroCreate` | 🟢 | sema · async_lowering |
| `§440` | Des awaits dans des positions eager non descendues atteignent la machine en suspensions inline non documentées | 🟢 | sema · async_lowering |
| `§441` | Upsert : la fusion ne rapproche pas les `throws` des rôles émis — faux E0005 sur un programme correct | 🟢 | sema · idioms |
| `§442` | `realloc_idiom` dépose `range.hi` comme « preserved » sans vérifier `range.lo == 0` | 🟢 | sema · idioms |
| `§443` | Le label `join.len.gep` nomme deux instructions : le GEP du header et le load de la longueur | 🟢 | codegen · labels |
| `§444` | `permute` panique sur une table de slots plus courte que les champs, au lieu de l'erreur typée que son propre commentaire annonce | 🟢 | codegen · layout |
| `§445` | L'ordre des cleanups sur l'arête break/continue contredit la propriété de `cleanup_chain` | 🟢 | codegen · cleanups |
| `§446` | Aucun garde codegen contre deux entrées de teardown au même champ de frame | 🟢 | codegen · async |
| `§447` | `normalize` : « the ONLY await shape » contredit par son propre code | 🟢 | docs · sema |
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

**Docs** : `.claude/docs/stdlib/io.md` (le contrat manuel « defer closes ») contre `.claude/docs/stdlib/net.md` (le drop ferme).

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

### §384 — `FieldStoreRule::Constructor` clé `(classe, champ)` sans identité de récepteur : fuite de la valeur déplacée d'un autre objet 🟢

Dans un constructeur, le set `stored: HashSet<(TypeId, u32)>` marque « ce champ
a reçu un store » par paire (classe, champ), sans le récepteur. Un store vers
le champ d'un *autre* objet (`parent.next = …`) insère `(origin, index)` et est
décliné `FirstStore` — l'ancienne valeur de `parent` n'est libérée par
personne ; en miroir, le premier store à `self` du même champ est traité comme
un déplacement et émet une release sur un slot que le constructeur n'a jamais
écrit (inoffensif tant que le teardown garde son test de nullité, mais la règle
repose sur ce filet). La règle `General` du même fichier clé bien par
récepteur — deux notions de place dans un seul fichier.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/field_store.rs` (`FieldStoreRule::Constructor`).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`.

**Repro** : `class Node { next : Node[]; constructor(parent : Node) { parent.next = malloc<Node[]>(1); self.next = malloc<Node[]>(1); } }` — l'ancien `parent.next` n'est libéré par personne.

**Ce qui bloque** : `(classe, champ)` n'est pas une place ; une place a une
racine. Le récepteur de la règle `Constructor` étant `self` par définition, la
porte est de distinguer « le récepteur est `self` » de « le récepteur est autre
chose » et de décliner la règle pour ce dernier.

**Garde** : un échantillon `ALLOC_BALANCED` du repro.

**Sévérité** : 🟢 (fuite, jamais une double libération).

**Dépendances** : aucune.

### §461 — Transférer un payload d'enum hors de son scruté est refusé, pas déplacé 🟡

Le double free d'un payload consommé via son binder est aujourd'hui arrêté
par un refus : consommer un
binder de `match` (`own`, `free`, `return`, `throw`, `spawn`, `Shared::wrap`)
est rejeté en E0502. La forme utile — prendre le payload, vider la case d'union
du scruté, laisser la `DropEnumPayload` tag-keyée voir une case vide — reste à
écrire : sans elle, `match m { Msg::Text(s) => eat(s) }` ne compile plus.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/binders.rs` (le
set des binders), `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`
(`bind_enum_payload`), `…/stmt/drop_enum.rs` (teardown null-safe) et
`hir_passes/memory/drop_insertion` (drops de bras).

**Repro** : `tests/samples/compile_fail/ownership/match_payload_binder_handed_to_own.axle`
— il devra devenir `compile_pass` quand le handoff existera.

**Ce qui bloque** : un modèle de move partiel du scruté, par bras ; une
suppression flow-insensible de la `DropEnumPayload` fuit sur les autres
variantes, et un « take » inconditionnel double-libère sous garde.

**Garde** : le sample jumeau
`compile_pass/memory/match_payload_binder_read_by_a_borrowed_callee.axle`
(compteur de drop à 1) reste vert pendant la transition.

**Sévérité** : 🟡 (la forme est refusée, pas fausse).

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

### §380 — La condition d'une boucle est hors du fixpoint du lattice de propriété : un use-after-consume est accepté 🟡

`HirStmtKind::While` marche la condition une fois avec l'état d'entrée, puis
`walk_loop_body_fixpoint` ne réitère que sur le corps. Or la condition est
réévaluée à chaque itération avec l'état que le corps a laissé : une liaison
consommée dans le corps puis relue dans la condition au tour suivant n'est
jamais re-vérifiée. Le `DoWhile`, qui marche la condition *après* le corps,
attrape bien la forme de base — les deux boucles ne modélisent pas la même
chose, ce qui prouve le trou plutôt que le choix. Le `ForLoop` a en plus son
update marché avant le corps alors qu'il s'exécute après.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/walk/stmt.rs` (`HirStmtKind::While`, `HirStmtKind::ForLoop`), `.../flow/walk/branches.rs` (`walk_loop_body_fixpoint`).

**Docs** : `.claude/docs/memory/ownership/flow-lattice.md`, `.claude/docs/sema/checks/ownership.md`.

**Repro** :

```axle
let xs : i32[] = malloc<i32>(4);
let done : bool = false;
while (xs.len() > 0 && !done) {
    if (cond()) { free(xs); done = true; }
    else { xs = malloc<i32>(4); }
}
```

`axle check` accepte : aucun `use_after_consume`, alors que le meet de branche
met bien `xs` à `Dropped` dans le cycle du corps.

**Ce qui bloque** : le walker est un arbre, pas un CFG (§399). Modéliser le
header de boucle comme un nœud du cycle — comme `local_cfg` le fait déjà pour
le reclaim — est la porte ; sans elle, la condition reste lue avec l'état
d'entrée.

**Garde** : un `compile_fail` du repro ci-dessus, et le contrôle symétrique —
la même forme en `do … while` doit refuser aujourd'hui, ce qui épingle
l'asymétrie.

**Sévérité** : 🟡 (use-after-consume accepté — faux négatif de diagnostic).

**Dépendances** : §399.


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

### §383 — Les bras `catch` repartent de l'état pré-`try` : une consommation faite dans le `try` est invisible du handler 🟢

`walk_stmt`'s `TryCatch` clone `entry` comme état de départ de chaque catch.
Sémantiquement, un catch est entré depuis n'importe quel point levant du `try`,
où des consommations ont pu avoir lieu ; l'état correct est le meet des états
aux points de levée. Un binding consommé dans le `try` avant le `throw` est
donc relu `LiveOwned` dans le catch, et aucun `use_after_consume` n'est émis.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/walk/stmt.rs` (`HirStmtKind::TryCatch`).

**Docs** : `.claude/docs/memory/ownership/flow-lattice.md`, `.claude/docs/sema/checks/ownership.md`.

**Repro** :

```axle
try {
    free(buf);
    throw IOException("x");
} catch (e : IOException) {
    print(buf[0]);
}
```

**Ce qui bloque** : le doc de module assume un « best-effort » sur les bras
d'exception, mais le trou n'était listé nulle part. Le meet aux points de levée
demande de savoir quels nœuds lèvent — le fait que `may_throw` établit déjà
(§397 pour l'unicité de la dérivation). À défaut, un refus conservateur de la
lecture dans un catch d'un local possédé vivant au `try` fermerait la forme au
prix de faux positifs.

**Garde** : un `compile_fail` du repro ci-dessus.

**Sévérité** : 🟢 (use-after-consume accepté dans le handler).

**Dépendances** : §399, §397.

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

**Docs** : `.claude/docs/sema/checks/exception-and-return.md`, `.claude/docs/sema/typing/assignability.md`.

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
sont parcourues à toute profondeur), les probes 3 et 4 sont le double free du binder (corrigé depuis) et §427.*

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

## Codegen — caches, IR et émission

### §409 — `union_storage` plafonne l'alignement à 8 : payload d'enum vectoriel sous-aligné 🟢

`enum_body` mesure `max_align` sur les structs de variantes, mais
`union_storage` projette l'alignement sur un entier `i8`/`i16`/`i32`/`i64` :
tout align ≥ 8 (16, 32) devient un stockage `[K x i64]` d'align 8. Une variante
à champ vectoriel exige 16 ou 32 (`rank.rs` le documente pour les *champs*,
en reconnaissant que LLVM donne à `<8 x float>` un alignement de 32) — le
payload est adressé sous-aligné par rapport à ce que `struct_gep` suppose de
son hôte.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs` (`union_storage`), contre `crates/2-sema/axle_sema/src/hir_analyses/layout/field_layout/rank.rs`.

**Docs** : `.claude/docs/sema/analyses/object-layout.md`.

**Repro** : `enum V { A(vec4f v) }` puis `match v { V::A(x) => … }` — le
payload est lu à un offset non multiple de 16.

**Ce qui bloque** : trancher la manifestation : si les loads de champ vectoriel
attachent `align 16` sur un stockage d'align 8, c'est de l'UB ; s'ils n'en
attachent pas, c'est lent mais correct. La correction est un stockage aligné
(une variante `[K x <aligné>]` ou un attribut `align` sur l'alloca du corps).

**Garde** : un test IR-text sur l'enum du repro : le stockage du corps porte
l'alignement du payload le plus exigeant.

**Sévérité** : 🟢 (layout faux ; corruption seulement si des loads revendiquent
l'alignement naturel).

**Dépendances** : aucune.

### §427 — `Nullable<T> as ptr` est classé Reinterpret sur la foi d'un commentaire faux : erreur interne sur un programme accepté 🟢

Le commentaire de `is_reinterpretable_ptr` affirme « a nullable carries a raw
pointer payload » — faux pour tout inner value-primitive : `Nullable<i32>` est
une paire `{ i1 present, i32 value }`. Codegen ne reconnaît ni struct ni
nullable dans `reinterpret` : le cast d'un programme que sema a accepté tombe
dans `reinterpret_type_mismatch` — une erreur interne (violation de CONV-020 :
une régression de classifieur présentée comme diagnostic compilateur). Pour un
inner pointer-shaped (`string?`, `Foo?`) le cast est correct : la valeur *est*
le pointeur. Le miscompile silencieux craint par le probe est réfuté — le
défaut est la voie d'erreur et le commentaire.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/cast_classify.rs` (`is_reinterpretable_ptr`), `crates/3-codegen/axle_codegen/src/hir_codegen/expr/casts.rs` (`reinterpret`), `crates/3-codegen/axle_codegen/src/hir_codegen/types/nullable.rs` (la représentation).

**Docs** : `.claude/docs/sema/typing/assignability.md`.

**Repro** : `let n : i32? = null; let p = n as ptr<i32>;` — accepté par sema,
erreur interne à l'émission.

**Garde** : gater le bras `Nullable(_)` sur `!is_tagged`, ou router le tagged
vers une erreur sémantique nommée ; un `compile_fail` du repro ci-dessus.

**Sévérité** : 🟢 (erreur interne sur programme accepté, jamais un
miscompile).

**Dépendances** : aucune.

---

### §443 — Le label `join.len.gep` nomme deux instructions : le GEP du header et le load de la longueur 🟢

`array_len_field(...)` puis `load_int_at(...)` reçoivent la même constante
`LL_JOIN_LEN_GEP` — LLVM renomme la seconde en `join.len.gep.1`, exactement le
scénario que `labels.md` règle 3 interdit (« LLVM renames the second of two
equal names, which turns an IR-shape guard that asserts on the dump into a
false negative »). Les autres lecteurs de header utilisent deux noms distincts
`…GEP` / `…LOAD`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/join_create.rs`, `labels/concurrency.rs`.

**Docs** : `.claude/docs/codegen/labels.md` (règle 3).

**Garde** : un test de distinctness dans `labels/tests.rs` (famille
concurrency), ou un lint qui refuse qu'une constante `*GEP*` alimente
`load_*_at`.

**Sévérité** : 🟢 (guard IR-shape en fausse négative, pas de miscompile).

**Dépendances** : aucune.

### §444 — `permute` panique sur une table de slots plus courte que les champs, au lieu de l'erreur typée que son propre commentaire annonce 🟢

`let slot = slots[logical] as usize;` indexe `field_slots(id)` sans borne :
une table sema tronquée est un index-out-of-bounds → panic du compilateur. Le
commentaire au-dessus promet le contraire (« the refusal keeps an impossible
state from becoming a silent one ») et la garde juste en dessous refuse typé le
sens inverse (`slot >= placed.len()`). Le jumeau correct existe :
`physical_field_descs` opte par `.get_mut(phys)?`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/types/decl_types.rs` (`permute`).

**Repro** : pas de programme Axle — forger un HIR où `field_slots(id)` rend
une table courte (unit test dirigé).

**Garde** : `slots.get(logical).copied().ok_or_else(…)?` + le test unitaire
dirigé.

**Sévérité** : 🟢 (panic potentiel du compilateur sur un drift sema qui
n'existe pas aujourd'hui).

**Dépendances** : aucune.

### §459 — Une écriture dans un champ inliné du parent n'invalide pas son cache de load 🟢

`assign_into_inlined_field` (`p.a = …`) écrit dans le slot du parent sans passer
par `after_store`, donc la valeur agrégate du parent mise en cache reste
périmée — la même invalidation manquante que pour un tableau inline,
par une autre porte.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/assignment/mod.rs`
(`assign_into_inlined_field`), `expr/super_call.rs` et `construct_in_place`.

**Repro** : `let p : P = …; let c : P = p; p.a = …; let d : P = p;` — `d` relit
l'ancien `p`.

**Ce qui bloque** : router l'écriture par la même invalidation que tout autre
store (le slot racine), au lieu d'un chemin propre.

**Garde** : un test d'IR-text frère de ceux de l'écriture par index.

**Sévérité** : 🟢 (miscompile silencieuse, forme rare).

**Dépendances** : aucune.

## Stdlib, runtime et surface

### §406 — `jsonValidate` : récursion mutuelle sans garde de profondeur → stack overflow sur entrée non fiable 🟡

`__jsonParseValue` ↔ `__jsonParseObject` / `__jsonParseArray` s'appellent en
récursion mutuelle sans aucun compteur de profondeur (aucun `depth` dans le
fichier). La doc de `jsonValidate` le présente comme la porte de contrôle
d'entrée non fiable — c'est elle-même le vecteur : chaque niveau d'imbrication
empile au moins deux frames, et un stack overflow en code compilé Axle est un
SIGSEGV du processus, pas une exception rattrapable. Le parser frontend a
`MAX_PARSE_DEPTH = 32` justifié par « a DoS, since the parser is the public
entry » — la politique n'est pas appliquée au parseur JSON de la stdlib.

**Où** : `crates/5-stdlib/axle_stdlib/axle/text/json.axle` (`__jsonParseValue`, `__jsonParseObject`, `__jsonParseArray`, entrée publique `jsonValidate`).

**Docs** : `.claude/docs/stdlib/text.md`.

**Repro** : `jsonValidate("[" .repeat(200_000) .concat("]" .repeat(200_000)))` —
crash avant tout `catch`.

**Ce qui bloque** : rien mécaniquement — un compteur de profondeur passé en
paramètre des trois fonctions, borné à la même constante que le frontend,
ferme la forme. La question est la politique : refuser au-delà d'une profondeur
(`ParseException`) ou itératif.

**Garde** : un `compile_pass` du repro ci-dessus attendant une `ParseException`
à la profondeur refusée, pas un crash.

**Sévérité** : 🟡 (crash/DoS atteignable sur entrée non fiable).

**Dépendances** : aucune.


### §385 — Le doc de `HashMap.getOrDefault` affirme que `get` lève, `get` retourne `null` 🟢

`getOrDefault` dit « returns `defaultValue` on miss **instead of throwing** »
et « the only safe way to use `get` without catching the exception ». Or `get`
retourne `V | null` et ne lève jamais — le header de classe le documente ainsi.
Un lecteur qui croit le commentaire de `getOrDefault` écrit des `try/catch`
inutiles ou évite `get` à tort. Résidu probable d'une ancienne sémantique de
`get`.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`getOrDefault`, contre `get` et le header de classe).

**Docs** : `.claude/docs/stdlib/collections.md`.

**Ce qui bloque** : rien — la correction est de réécrire le doc-comment de
`getOrDefault`, et de relire `collections.md` au même geste : ses phrases sur
`get` sont-elles à jour ?

**Garde** : aucun gate ne compare deux commentaires entre eux ; la garde est la
relecture du module dans la PR.

**Sévérité** : 🟢 (doc contredite par le code, surface utilisateur).

**Dépendances** : aucune.

### §386 — `__axle_tls_read` retourne `0` à la fois pour EOF et pour des arguments invalides 🟢

`__axle_tls_read` retourne `0` quand `buf.is_null() || max <= 0`, le même code
que la fin de flux, alors que `TLS_ERROR` (`-1`) existe pour les erreurs. Un
appelant qui veut distinguer « flux fini » d'« appel mal formé » ne peut pas le
faire, et un tampon nul lu comme une fin propre masque le défaut au lieu de le
signaler.

**Où** : `crates/5-stdlib/axle_tls/src/lib.rs` (`__axle_tls_read`).

**Docs** : `.claude/docs/stdlib/net.md`.

**Repro** : un appel `__axle_tls_read(conn, null, 0)` retourne `0` (fin propre)
au lieu de `-1`.

**Ce qui bloque** : rien côté mécanisme — le code `-1` existe déjà pour
`TLS_ERROR`. La seule question est les appelants actuels : s'ils traitent déjà
`0` comme « ne plus lire », le changement est iso-comportement pour eux.

**Garde** : un test unitaire du shim sur les deux entrées (`null`, `max <= 0`)
attendant `-1`.

**Sévérité** : 🟢 (robustesse, jamais de corruption).

**Dépendances** : aucune.

### §387 — `printf` : une directive sans argument est silencieusement avalée 🟢

`interpolate_format` consomme `%d` (avance de 2) même quand
`arg_idx >= args.len()` : la directive disparaît de la sortie sans trace, là où
imprimer la directive telle quelle (robuste) ou lever (strict) signalerait le
décalage. Les cas limites `%` final et `%l` orphelin sont, eux, correctement
traités.

**Où** : `crates/4-runtime/axle_runtime/src/ffi/printf.rs` (`interpolate_format`).

**Docs** : `.claude/docs/runtime/console.md`.

**Repro** : `print("%d %d", 1)` — la seconde directive disparaît de la sortie.

**Ce qui bloque** : rien mécaniquement. La question est la politique : le
runtime n'a pas de canal d'erreur pour `print` — imprimer la directive
littérale est le comportement le plus proche d'aujourd'hui sans surface
nouvelle.

**Garde** : un test du runtime sur `%d` sans argument.

**Sévérité** : 🟢 (comportement observable, pas de corruption).

**Dépendances** : aucune.

### §388 — `size()` tronque en `i32` sur les trois collections 🟢

`ArrayList.size`, `HashMap.size` et `HashSet.size` retournent `self.len as i32`
alors que `len`, `cap` et tous les index internes sont des `i64`. Au-delà de
2³¹−1 éléments, la taille devient négative ou fausse silencieusement, sans
garde ni doc. `indexOf` côté chaînes porte la même borne.

**Où** : `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`, `hashmap.axle`, `hashset.axle` (les `size()`).

**Docs** : `.claude/docs/stdlib/collections.md`.

**Ce qui bloque** : passer la surface à `i64` est un changement breaking
(CONV-035 : `docs/` et CHANGELOG dans le même geste) — d'où l'intérêt de le
savoir tôt. Une garde intermédiaire (lever au-delà de `i32::MAX`) garderait la
surface mais ajoute un branchement par appel sur un chemin chaud.

**Garde** : le compteur d'allocations ne voit pas ce chemin et une collection
de `i32::MAX + 1` éléments est hors coût de CI ; la garde honnête est la
migration de surface, avec un test unitaire du cast dans la PR.

**Sévérité** : 🟢 (surface mensongère à la borne ; faible plausibilité).

**Dépendances** : aucune.

### §389 — Le durcissement FFI des flux est asymétrique : lecture bornée à 64 Ko, écriture non bornée 🟢

`streamReadInto` borne `max` à `MAX_READ_BYTES` (64 Ko) comme « seconde ligne
de défense » contre une arithmétique Axle fausse ; `streamWriteFrom` applique
la même confiance au `len` de la source mais aucune borne symétrique à
l'écriture — la défense n'existe que dans un sens. Effet secondaire de la borne
de lecture : un `readInto` appelé avec un tampon de 1 Mo est tronqué
silencieusement à 64 Ko par appel — seize fois plus d'itérations de boucle sur
un gros transfert, sans que la doc le dise.

**Où** : `crates/5-stdlib/axle_stdlib/native/net/stream.rs` (`streamReadInto` contre `streamWriteFrom`, `MAX_READ_BYTES`).

**Docs** : `.claude/docs/stdlib/net.md`.

**Ce qui bloque** : symétriser est un choix à trancher : soit la borne existe
des deux côtés (et la doc dit pourquoi un `write` de 1 Mo s'échantillonne),
soit aucun des deux (et la « seconde ligne de défense » est assumée perdue).
La valeur documentée du clamp lecture doit être tranchée avant d'écrire le
code.

**Garde** : un test du shim : un `writeFrom` de plus de 64 Ko écrit tout — ou
est tronqué comme la lecture, la même valeur des deux côtés.

**Sévérité** : 🟢 (robustesse/perf, jamais de corruption).

**Dépendances** : aucune.

### §412 — `Random.nextRangeI32/I64` tire par modulo : biais de `2^64 mod span` sur les plages non puissances de deux 🟢

`let r = next_global_u64() % span;` puis `min + r as i32` / `min + r as i64`.

**L'hypothèse « sort de l'intervalle » est réfutée par la mesure** : la
composition `r as i32` puis `min +` est une bijection modulo `2^32`, donc
`min + (r as i32)` ≡ `min + r` exactement tant que `r < span` — et
`min + r ∈ [min, max)` par construction. Rejoué sur 20 millions de tirages pour
`(i32::MIN, i32::MAX)`, pour `(-2e9, 2e9)` et pour la plage `i64` complète :
zéro valeur hors intervalle. Ce qui reste, et que l'entrée garde, est le biais
de `next_global_u64() % span` — non nul dès que `span` ne divise pas `2^64`,
infime sur une grande plage, réel sur une petite (`span` = 3 : un tirage sur
trois est plus probable d'un facteur 2^64/3).

**Où** : `crates/5-stdlib/axle_stdlib/native/numeric/random.rs` (`__axle_stdlib_random_nextRangeI32`, `nextRangeI64`).

**Docs** : `.claude/docs/stdlib/numeric.md`.

**Repro** : un test du shim qui compare les fréquences de `nextRangeI32(0, 3)`
sur 2^24 tirages — le rapport max/min des trois classes doit rester sous le
biais d'un rejet par seuil (aujourd'hui il ne l'est pas).

**Ce qui bloque** : rien mécaniquement — le rejet par seuil ou la décomposition
large→étroit supprime le biais ; le coût est une boucle de rejet bornée.

**Garde** : le test de fréquence ci-dessus, et le test d'intervalle existant
étendu à `(i32Min, i32Max)` pour épingler la partie déjà correcte.

**Sévérité** : 🟢 (distribution légèrement non uniforme, jamais hors bornes).

**Dépendances** : aucune.

### §413 — `parseBool` accepte des orthographes non documentées (`"1"`, `"yes"`, `"no"`) 🟢

La surface `.axle` documente « Parse `"true"` / `"false"` … @throws
ParseException for any other text » ; le shim accepte six orthographes (`t ==
"1" || t.eq_ignore_ascii_case("yes")` …) et les tests Rust verrouillent le
comportement étendu. Toute validation d'entrée fondée sur le contrat documenté
est contournée dans les deux sens.

**Où** : déclaration `crates/5-stdlib/axle_stdlib/axle/text/text.axle`, implémentation `native/text/text.rs`.

**Docs** : `.claude/docs/stdlib/text.md`.

**Ce qui bloque** : rien — trancher la surface (le doc suit le code ou le code
suit le doc) et faire les deux dans le même commit. La doc est plus stricte ;
l'élargissement silencieux d'un parseur de validation est du côté risqué.

**Garde** : un test de surface sur `parseBool("1")` — l'attente est celle que la
décision tranchera.

**Sévérité** : 🟢 (contrat contredit par le code).

**Dépendances** : aucune.

### §424 — `port as u16` sans garde sur `Socket` et `ServerSocket` : -1 devient 65535, 65536 devient 0 (port choisi par l'OS) 🟢

`Socket::new(host, -1)` s'enregistre sur 65535 et s'y connecte ;
`ServerSocket::new(65536)` wrappe en 0 = port choisi par l'OS — la doc promet
« port (1..65535) » et « 0 lets the OS pick » : un `bind()` demandé sur 65536
réussit sur un port arbitraire sans erreur. Le module dns a la garde — le nid
est l'absence de garde partagée à la frontière FFI, pas l'oubli isolé ; trois
occurrences pour un seul pesticide (§414 porte la quatrième, TLS).

**Où** : `crates/5-stdlib/axle_stdlib/native/net/socket.rs` (`Socket::new`), `server_socket.rs` (`ServerSocket::new`), contre `dns.rs:127` (la garde qui existe).

**Docs** : `.claude/docs/stdlib/net.md`.

**Repro** : `new ServerSocket(65536).bind()` — `getLocalPort()` rend un port
éphémère.

**Garde** : un helper `port_checked(i32)` unique levant `IllegalArgumentException`, appelé par les trois sites ; test sur -1 et 65536.

**Sévérité** : 🟢 (wrap silencieux, doc contredite).

**Dépendances** : §414.

### §425 — `parseF64` accepte `inf`/`NaN` et convertit l'overflow en infini 🟢

`str::parse::<f64>()` accepte la grammaire std étendue (`inf`, `infinity`,
`NaN`, casses mêlées, `+` initial) et rend `Ok(±inf)` pour `1e400`. La doc
promet `ParseException` pour « not a valid float literal » — exactement la
brèche de §413 : un parseur de validation élargi en silence, verrouillé par les
tests Rust de l'extension.

**Où** : `crates/5-stdlib/axle_stdlib/native/text/text.rs` (`parseF64`), surface `axle/text/text.axle`.

**Docs** : `.claude/docs/stdlib/text.md`.

**Repro** : `parseF64("inf")` → +∞ sans exception ; `parseF64("1e400")` → +∞.

**Garde** : le tranchage doc-vs-code de §413 ferme les deux ; un test de surface
par orthographe (`inf`, `NaN`, `1e400`).

**Sévérité** : 🟢 (contrat contredit par le code).

**Dépendances** : §413.

### §430 — Le code de sortie Windows d'un enfant mort par faute rend un `i32` négatif, incohérent avec unix 🟢

> **À reconfirmer :** le comportement est certain ; la sévérité dépend de la
> politique documentée de `waitFor`, qui ne tranche pas.

`GetExitCodeProcess` rend un `DWORD` ; `code as i32` le fait passer négatif
au-delà de 2³¹−1 — un enfant mort par access violation (0xC0000005) rend
-1073741819 côté Windows. Le cousin unix rend `WEXITSTATUS` (0..255) ou
`NO_STATUS` (-1) pour une mort par signal : le même `waitFor()` multiplateforme
rend deux valeurs de sémantiques différentes.

**Où** : `crates/5-stdlib/axle_stdlib/native/sys/subprocess/spawn/sys_windows.rs` (`code as i32`), contre `sys_unix.rs`.

**Docs** : `.claude/docs/stdlib/sys.md`.

**Garde** : documenter la représentation (le u32 brut round-trippe si le caller
re-caste) ou mapper les codes d'exception NT sur `NO_STATUS` comme unix.

**Sévérité** : 🟢 (incohérence multiplateforme documentaire).

**Dépendances** : aucune.

### §431 — `CountDownLatch` construit avec un compte négatif naît ouvert, sans doc 🟢

`TaskLatch::new` borne `count < 0` à 0 : `waitFor()` passe immédiatement. La
doc ne dit pas qu'un compte négatif ouvre d'office — Java lève
`IllegalArgumentException`. Le sémaphore frère documente le même choix (« a
negative count is read as none ») : l'incohérence est entre les deux docs, pas
dans le code.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/wait/latch.rs`, surface `axle/concurrent/concurrent.axle`.

**Docs** : `.claude/docs/stdlib/concurrent.md`.

**Garde** : une ligne de doc alignée sur le sémaphore, ou la garde Java.

**Sévérité** : 🟢 (doc-absente sur un choix silencieux).

**Dépendances** : aucune.

---

### §415 — `LocalDateTime.plusDays` wrappe alors que la politique documentée du module temps est la saturation 🟢

`std/time` sature à chaque opération et la doc le pose comme l'invariant du
module temps (« a far-future instant stays in the future »). Le module frère
`datetime`, opérant sur les mêmes i64-millis-since-epoch, fait du
`self.millis + (days as i64) * __dtMsPerDay()` brut : un `plusDays` sur un
instant extrême wrappe vers un passé lointain, sans garde ni test.
`buildEpochMillis` compose sept multiplications sans garde.

**Où** : `crates/5-stdlib/axle_stdlib/axle/time/datetime.axle` (`plusDays` et frères, `buildEpochMillis`), contre `axle/time/time.axle` (`__saturatingAdd`/`__saturatingSub`).

**Docs** : `.claude/docs/stdlib/time.md`.

**Repro** : `LocalDateTime.fromMillis(i64Max()).plusDays(1000)` — l'instant
wrappe négatif, `getYear()` absurde.

**Ce qui bloque** : rien mécaniquement — les saturations existent déjà dans
`time.axle` et sont réutilisables. La question est la surface : l'ajout de
méthodes `plusDaysSaturating` ou le basculement silencieux de la politique
(braking change pour les programmes qui comptent sur le wrap).

**Garde** : un test du module sur `fromMillis(i64Max()).plusDays(1000)`.

**Sévérité** : 🟢 (overflow silencieux, incohérence de politique entre deux
modules frères).

**Dépendances** : aucune.

### §416 — `parseIso8601` accepte un point décimal sans aucun chiffre 🟢

Après le `DOT`, `millis` reste 0 et la boucle de collecte des digits n'exécute
aucune itération si l'octet suivant n'est pas un chiffre ; le parseur enchaîne
sur le `Z` et accepte `"2026-05-10T14:23:45.Z"`. La doc du module met en avant
le refus strict (« anything after the optional Z is refused ») — la
permissivité inverse n'est documentée nulle part.

**Où** : `crates/5-stdlib/axle_stdlib/axle/time/datetime.axle` (`parseIso8601`).

**Docs** : `.claude/docs/stdlib/time.md`.

**Ce qui bloque** : rien — exiger au moins un digit après le point.

**Garde** : un test du parseur sur la chaîne du repro, attente
`ParseException`.

**Sévérité** : 🟢 (parse trop permissif).

**Dépendances** : aucune.

### §422 — `SubProcess.getStdout` / `getStderr` : un NUL écrit par l'enfant lève l'exception non déclarée 🟢

Le commentaire de `captured_text` affirme « Lossy, and deliberately: a child's
output is whatever bytes it wrote » — mais `String::from_utf8_lossy` ne
remplace que l'UTF-8 *invalide* : 0x00 est UTF-8 valide, survit, et `from_rust`
lève `ILLEGAL_ARGUMENT`. La surface ne déclare aucun `!`. C'est le même nid que la passerelle stricte : l'invariant NUL défendu par
un raise en aval de l'entrée.

**Où** : `crates/5-stdlib/axle_stdlib/native/sys/subprocess.rs` (`getStdout`/`getStderr`), surface `axle/sys/process.axle`.

**Docs** : `.claude/docs/stdlib/sys.md`.

**Repro** : un enfant qui écrit `a\0b` sur stdout, puis `getStdout()`.

**Garde** : le test du shim de la passerelle stricte couvre cette voie — un test par voie
de matérialisation (locale, enfant, réseau).

**Sévérité** : 🟢 (exception non déclarée).

**Dépendances** : aucune.

### §458 — `print` d'une `string` à NUL intérieur s'arrête au NUL 🟢

La passerelle `stringFromBytesRaw` préserve désormais un NUL intérieur — c'est
voulu : ses octets viennent d'une string Axle ou d'un alphabet ASCII. Mais
`print`/`println` décode un `%s` par `CStr` : un NUL dans la valeur tronque la
sortie au premier octet, silencieusement.

**Où** : `crates/4-runtime/axle_runtime/src/ffi/printf.rs` (`Slot::CStr`, `push_slot`).

**Repro** : `stringFromBytesRaw` sur `A\0B`, puis `print(s)` — seul `A` sort.

**Ce qui bloque** : le slot `%s` doit lire l'en-tête Axle (`ptr - 8`, masque
`STRING_STATIC_LEN_TAG`) au lieu de `CStr::from_ptr` ; le test `printf_s` qui
passe des `CString` suit.

**Garde** : un test du shim sur un NUL au milieu et un NUL final.

**Sévérité** : 🟢 (troncature silencieuse d'une sortie, jamais de corruption).

**Dépendances** : aucune.

## #glm — audit GLM (2026-11-01)

*Passe d'audit menée en dehors des campagnes précédentes. Les entrées dont le
mécanisme a été **vérifié** — code relu et, quand il se reproduit, repro rejoué
sur `target/release/axle.exe` — ont été promues dans le corps du fichier, à leur
famille, en gardant leur `§`. Restent ici celles dont le mécanisme n'a pas été
rejoué ; `§390` porte encore sa marque **À reconfirmer**.*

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

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`, `.claude/docs/memory/ownership/escape-analysis.md`.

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

### §408 — branch-outline perd l'écriture d'un local externe jamais lu dans la région 🟡

La passe extrait une région lourde dans une fonction `<name>$tail` et capture
les locaux **lus** hors-déclarés (`outer = read_locals − declared`). Une
écriture d'un local externe jamais relu à l'intérieur de la région n'entre ni
dans `outer` ni dans les captures : l'écriture s'effectue sur la copie du
callee, le caller garde l'ancienne valeur. La passe promet « every split
function is unchanged in behaviour » et admet `RegionAt::Then/Else` — du code
s'exécute après la branche. Le test existant couvre le cas écrit-**et**-lu
(refusé) ; le cas écrit seul ne l'est par rien.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/branch_outline/region.rs` (`outer` dérivé de `read_locals` seul ; les écritures `Place` enregistrent `written_locals` sans lecture).

**Docs** : `.claude/docs/sema/transforms/branch-outline.md`.

**Repro** :

```axle
fn f(b : bool) : i32 {
    var hit : i32 = 0;
    if (b) {
        let buf : u8[] = malloc<u8>(64);
        init(buf);
        hit = 1;
    }
    return hit;
}
```

rend 0 même quand `b` est vrai, si la branche forme une région candidate.

**Ce qui bloque** : capturer aussi les locaux écrits (par référence ou en
retournant un tuple de sorties) change la signature des fonctions extraites ;
le refus simple d'une région qui écrit un local externe jamais lu est la porte
à coût nul.

**Garde** : un `compile_pass` du repro ci-dessus (rend 1 quand `b`), rouge sans
le correctif.

**Sévérité** : 🟡 (miscompile silencieuse — effet de bord abandonné).

**Dépendances** : aucune.

### §410 — Or-patterns : les payloads des branches suivantes sont chargés même après un match antérieur 🟢

> **À reconfirmer :** l'exécution inconditionnelle des chargements est certaine
> côté codegen ; il manque de vérifier que sema interdit les or-branches de
> formes différentes ou à sous-patterns déréférençants.

`match_or` évalue `pattern_matches` de **chaque** branche puis fold avec
`cond_or`. Le court-circuit ne protège que le prédicat : `bind_enum_payload`
émet allocas, GEPs et loads avant que le fold ne court-circuite. Pour
`E::A(_) | E::B("x")` sur une valeur `A`, le stockage union est relu comme
payload de `B` et le sous-pattern `"x"` déclenche une comparaison de string sur
un pointeur qui n'en est pas un. Les binders des deux branches écrasent aussi
la même entrée de `cg.state.bindings.locals`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_pattern.rs` (`match_or`), `expr/match_enum.rs` (`bind_enum_payload`).

**Docs** : `.claude/docs/codegen/lowering/control-flow.md`.

**Repro** : `enum E { A(i32 n), B(string s) }` puis `match e { E::A(_) | E::B("x") => arm1, _ => arm2 }` sur une valeur `A`.

**Ce qui bloque** : la porte propre est de protégé chaque binder par son
prédicat (un bloc par branche de l'or), ou de refuser en sema les or-branches
dont les payloads déréférencent — à trancher après la lecture des patterns
côté `hir_builder`.

**Garde** : un `compile_pass` du repro attendu arm2 (ou arm1 sans crash).

**Sévérité** : 🟢 (lecture hors variante potentielle).

**Dépendances** : aucune.

### §414 — TLS : tous les échecs indistinguables, `port as u16` wrappé, timeout négatif non spécifié 🟢

Un certificat invalide, un timeout de handshake, un reset réseau et un handle
inconnu répondent tous `TLS_ERROR = -1`, la seule distinction étant le texte
de `tlsLastError()` (256 octets, tronqué) — distinguer « certificat expiré »
(non retryable) de « timeout » (retryable) impose de parser un message en
anglais. Par ailleurs `port as u16` wrappe `-1` en 65535 sans erreur, et un
`timeoutMillis` négatif est traité comme « 0 = attente infinie » sans être
documenté.

**Où** : `crates/5-stdlib/axle_tls/src/lib.rs` (les retours `TLS_ERROR`), `axle_tls/src/stream.rs` (`port as u16`, `timeout_millis > 0`), surface `axle/net/tls.axle`.

**Docs** : `.claude/docs/stdlib/net.md`.

**Ce qui bloque** : la classification d'erreur demande une énumération de
retour nouvelle (un second canal : code structuré + message), donc un
changement d'ABI du shim — à arbitrer comme §0.0. Les wraps de port et de
timeout, eux, se ferment par un garde `IllegalArgumentException` sans ABI.

**Garde** : un test du shim : `tlsConnect(h, -1, 0)` lève, ne tente pas le port
65535.

**Sévérité** : 🟢 (diagnostic dégradé, wraps silencieux).

**Dépendances** : §386 (le même shim, autre code de retour).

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

*Les probes ouverts par la passe 2 sont tranchés ici : le probe 1 est le poll absent d'un natif sans `!`
(corrigé depuis), le probe 2 est clos sans finding (la promesse de couverture de
`HandleOrigins::minters` est tenue — les formes Index/TupleInit/Ternary/Match
sont parcourues à toute profondeur), les probes 3 et 4 sont le double free du binder (corrigé depuis) et §427.
Ces trois-là, rejoués, ont rejoint le corps du fichier ; restent ici les deux
findings d'overload et le reste de la passe.*

### §423 — `readAsync` : un 0x00 envoyé par le pair lève `ILLEGAL_ARGUMENT` (classe non déclarée) depuis le poller 🟢

`eager_read` et `ReadOp::try_complete` matérialisent `AxleString::from_bytes`
sur des octets bruts du réseau, sans filtre. Un pair distant qui envoie 0x00
fait lever `ILLEGAL_ARGUMENT` dans le contexte du poller io, alors que
`readAsync` déclare `! IOException`. C'est la première voie de la passerelle NUL contrôlée
par un attaquant distant.

**Où** : `crates/5-stdlib/axle_stdlib/native/net/async_io.rs` (`eager_read`, `ReadOp::try_complete`), surface `axle/net/net.axle` (`readAsync`).

**Docs** : `.claude/docs/stdlib/net.md`.

**Repro** : un serveur qui renvoie un corps contenant 0x00 à un client en `readAsync` — le await observe une exception de classe non déclarée.

**Garde** : un test d'intégration socket avec NUL dans le flux (le même geste
que la passerelle stricte et §422).

**Sévérité** : 🟢 (exception non déclarée, entrée distante).

**Dépendances** : §422.

### §428 — `tail` marqué sur un appel may_throw dont la poll/unwind-arm relit ensuite le frame du caller 🟢

> **À reconfirmer :** la contradiction des contrats est prouvée aux lignes ; le
> déclencheur (LLVM agit-il sur le hint ? le vérificateur rejette-t-il ?)
> demande un `--emit=llvm` — hors analyse par lecture.

`mark_tail_call` est posé dès que la position est tail et `FailShape::None` —
même pour un natif `! IOException`. Pour un callee may_throw, la poll et son
bras d'unwind (qui libère les locaux vivants du caller) sont émises *après* le
call marqué `tail`, avant le `ret`. Le contrat du kernel dit « the caller's
frame is dead at the call » — faux à ces sites. Deux gates qui ne se parlent
pas : `tail_call` ne lit pas `may_throw`, `calls.rs` ne lit pas `tail_position`
quand il émet la poll.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (`mark_tail_call` puis `emit_polled_unwind_check`), contrat : `axle_codegen_kernel/src/builder/instruction.rs` (« the caller's frame is dead at the call »).

**Docs** : `.claude/docs/codegen/lowering/calls.md`, `.claude/docs/codegen/lowering/exceptions.md`.

**Repro** : `fn f() : i32 { let s = makeString(); return nativeThrowing(s.len()); }` puis `--emit=llvm` : chercher `tail call` suivi de l'appel `axle_has_exception` dans le même bloc.

**Garde** : ajouter `!callee_may_throw` à la condition de `mark_tail_call`, ou
faire estampiller par sema `tail_site ⇒ may_throw = false` ; le test IR-text du
repro.

**Sévérité** : 🟢 (contrat contredit ; la manifestation dépend de LLVM).

**Dépendances** : aucune.

### §429 — `FrameLengths` estampe `Const` sans re-vérifier `rebound`, contrairement au chemin voisin `Complete` 🟢

> **À reconfirmer :** sain uniquement sous la prémisse inter-passes
> « `FrameConfinement::Confined` ⟹ jamais re-bindé », tenue par
> `IndexOnlyLocals` — prémisse plausible mais non re-prouvée, et qui traverse
> deux crates sans assertion.

Dans la même passe, `Complete::buffer_len` dégrade en `Header` tout local
présent dans `rebound` — le garde-fou documenté anti « compte du premier
tampon ». Mais `FrameLengths` (`.length` sur un buffer `lives_in_frame`)
estampe `Const(count)` sans consulter `rebound`. Si `IndexOnlyLocals`
sous-approxime jamais un re-bind, le `.length` d'un buffer re-alloué lit le
compte du **premier** tampon — le sens qui dé-guard un overrun.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/length/len_source.rs` (`FrameLengths` contre `Complete::buffer_len`).

**Docs** : `.claude/docs/sema/analyses/lowering-stamps/bounds-and-length.md`.

**Ce qui le prouverait** : un programme `let a = malloc<i32>(16); a = malloc<i32>(4); use a.length` où le premier malloc serait stampé Confined.

**Garde** : une ligne dans `len_source::run` — `debug_assert!` que les locals
de `frame.counts` ne sont pas dans `rebound` : le doublon de fenêtre d'écriture
entre les deux sous-passes devient impossible à rater.

**Sévérité** : 🟢 (prémisse non gardée ; faux sens potentiel d'un guard).

**Dépendances** : aucune.

### §432 — Deux doc-intros de passes promettent ce que le code refuse 🟢

Deux intros de module décrivent la passe à un stade antérieur du code :
`field_len` promet « a lambda keeps `Header` » alors que les lambdas sont
hoistées en fonctions et **sont** estampées `Const(n)` ; `licm` annonce que
`is_hoistable_load` admet `arr[k]` / `*p` alors que l'invariance et deux tests
verrouillent leur refus (« both can trap »). Même nid : une intro pas reprise
quand la surface s'est restreinte.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/length/field_len/mod.rs`, `crates/2-sema/axle_sema/src/hir_passes/loops/licm/mod.rs` (l'intro et `HoistRules::admits`).

**Docs** : `.claude/docs/sema/analyses/lowering-stamps/bounds-and-length.md`, `.claude/docs/sema/analyses/lowering-stamps.md` (les rangées « known gap » qui décrivent un trou inexistant).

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
propre), le champ vectoriel de classe est capé par `claimable_align` (§409
sans frère), la réassociation entière des réductions est exacte (langage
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

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`, `.claude/docs/codegen/lowering/exceptions.md`.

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

**Docs** : `.claude/docs/concurrency/thread-world.md`, `.claude/docs/codegen/lowering/concurrency.md`.

**Repro** : sous pression de pool (ou plateforme refusant le fault handler) : `try { spawn worker(sharedObj); } catch (e : IllegalStateException) { }` en boucle — fuite monotone de l'objet et du bloc.

**Ce qui bloque** : réordonner raise/pack autour d'un launch réussi (le refus
ne laisse alors rien à libérer), ou documenter le contrat de fuite dans
`spawn_door.rs` comme la porte OS-thread le fait.

**Garde** : un test runtime — mocker le refus, spawn avec un arg `Shared`,
compter les libérations.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : §174 (l'autre moitié de la famille « chemin d'erreur du
launch »), §280.

### §436 — Upsert : une affectation imbriquée dans la valeur d'update échappe à `mentions_local` — la fusion peut insérer sous une clé périmée 🟡

`recognise::at` refuse une valeur d'update qui lit le récepteur via
`mentions_local`, mais ce prédicat ne matche que `HirExprKind::Local` en
position de lecture : la cible d'un `Assign` vit dans un `HirLValue` que la
descente ne surfacet pas pour `Local`. Et `computes_in_place` accepte
`Assign`/`Compound` — l'affectation est un opérateur infixe général, produite
en toute position d'argument. Après fusion, `__upd = (w = w2)` est évalué
avant le branchement, et le bras miss réémet `m.put(w, __upd)` en relisant `w`
après réaffectation : insertion sous `w2` là où la source insérait sous
l'ancien `w`. Le garde qui défend exactement ce piège — `inert::mentions`
(« The write side is what the read side cannot see ») — n'est appliqué qu'aux
énoncés *entre* les deux appels, pas à la valeur d'update elle-même.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/idioms/upsert_idiom/recognise.rs` (`mentions_local`), `inert.rs` (les deux prédicats voisins).

**Docs** : `.claude/docs/sema/transforms/` (la page de l'idiome upsert), `docs/src/internals/loop-and-idiom-rewrites.md`.

**Repro** : `let c = m.getOrDefault(k, 0); m.put(k, k = k2);` (K == V) — après
fusion, le bras miss insère sous `k2`, la source sous `k`. Variante récepteur :
`m.put(k, (m = m2).something)` fait atterrir `setValueAt(slot)` dans `m2`.

**Ce qui bloque** : appliquer `inert::mentions` à la valeur d'update (le
prédicat existe, la porte aussi), ou faire traverser `mentions_local` par les
cibles d'écriture via `lvalue_write_target`.

**Garde** : un test upsert dont la valeur d'update est `Assign{target: Local,
value: …}` — refusé aujourd'hui il fusionne.

**Sévérité** : 🟡 (miscompile silencieuse de l'idiome réécrit).

**Dépendances** : §298 (les cinq rôles publics de l'idiome).

### §437 — Fission : une écriture d'un énoncé voisin sur un local lu par la borne ou la valeur de remplissage rend le bulk op faux 🟡

La whitelist de fission vérifie les cibles d'écriture contre `touched`
(induction + racines de tampons) — pas contre les `LocalId` que lisent la borne
`hi` de la condition ni la valeur de remplissage. Deux formes indépendantes :
(1) `for (i = 0; i < 8; i++) { a[i] = v; v = v + 1; }` — `v` est une feuille
arithmétique pure → `FillByte::Runtime(v)` évalué *une* fois par codegen, là où
la source l'évaluait *par itération* (`a = [v₀ × 8]` au lieu du gradient) ;
(2) borne dynamique C-style réévaluée à chaque itération (`n = n - 1` dans le
corps) — la réécriture minte `ArrayCopy` de range `0..n` évalué une fois
*avant* la boucle résiduelle qui décrémente `n` : deux fois plus d'éléments
copiés. Le doc de module affirme le contraire (« the residual loop can never
exit early ») — un construct *inclus* peut stopper la boucle originale tôt si
la condition lit un local qu'un frère écrit.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/idioms/array_idioms/fission.rs` (`touched_locals`, la whitelist), `recognise.rs` (`FillByte::Runtime`).

**Docs** : `docs/src/internals/loop-and-idiom-rewrites.md` (section fission), le doc-intro de `array_idioms/mod.rs`.

**Repro** : les deux formes ci-dessus, avec assert sur le contenu du tampon
après exécution.

**Ce qui bloque** : exiger qu'aucun frère n'écrive un local lu par la range ou
par la valeur de remplissage — la preuve du danger existe déjà ailleurs :
`realloc_idiom::guard_can_move` vérifie explicitement `leaves_place` sur sa
fenêtre.

**Garde** : la forme 1 doit rester une boucle scalaire (ou la fission déclinée)
— assert sur le contenu du tampon.

**Sévérité** : 🟡 (miscompile silencieuse, faux résultats sans bounds).

**Dépendances** : aucune.

### §438 — `CallSites` ne réécrit pas les appels async qui vivent dans les listes d'unwind-cleanup 🟢

> **À reconfirmer :** le mécanisme est tracé des deux côtés ; reste à prouver
> qu'aucune barrière (matérialisation du defer, normalisation du snapshot)
> n'empêche le `Call` d'atteindre le snapshot.

`CallSites::rewrite_block` marche le programme avec le visiteur canonique, qui
ne descend pas dans les listes de cleanup portées par les nœuds raiseurs — la
preuve interne est que trois passes du même dossier (`RefRewriter`, `Nuller`,
`drop_insertion`) manipulent `node_unwind_cleanups_mut_keeping_set`
explicitement, précisément parce que le squelette canonique ne les visite pas.
`CallSites` est la quatrième passe du dossier à devoir y passer et la seule qui
l'oublie. Véhicule : un `defer work();` où `work` est async (légal — E0767
exempte explicitement « a callee that is itself an async fn »), suivi d'un
throw : le chemin exception rejoue le snapshot, qui porte un `Call` nu vers ce
qui est maintenant une machine `i64 resume(frame*)`. L'invariant documenté
(« no plain `Call` to an async fn remains anywhere ») n'a pas de garde
mécanique sur les cleanups.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/mod.rs` (`CallSites`).

**Docs** : `.claude/docs/sema/transforms/async-lowering.md`.

**Repro** : `fn f(x : i32) : i32 ! E { defer work(); trigger(x); return 0; }` avec `work` async — le chemin levant appelle la machine avec les arguments utilisateur.

**Garde** : un sample `compile_pass` du repro, et un invariant « zéro
`HirCallTarget::Function` vers une fn async dans toute liste d'unwind ».

**Sévérité** : 🟢 (appel à mauvaise signature sur le chemin levant, si la
forme atteint le snapshot).

**Dépendances** : §342 (les mêmes listes).

### §439 — Un appel de méthode async dispatché par trait ne devient jamais un `CoroCreate` 🟢

> **À reconfirmer :** l'absence de réécriture est confirmée au niveau du pass ;
> c'est la *spellabilité* de la forme source (un `async` dans un impl de trait)
> qui n'a pas été tracée jusqu'au bout.

`CallSites` reconnaît deux orthographes de callee (`FunctionId`, `(class,
slot)`) et refuse `TraitMethod` sur `return` — mais le doc affirme « *every*
`Call` of an async fn becomes `CoroCreate` » sans nommer le dispatch par
trait, la troisième façon de nommer un callee. Rien dans
`trait_conformance.rs` / `trait_binding.rs` ne refuse une impl async (zéro
occurrence de `async`). Si la forme est spellable, `let s : T = c; await
s.work();` laisse un `Call(TraitMethod)` vers la machine — la famille du bug
corrigé pour les méthodes statiques (`async_static_method_coro_create.axle`),
côté dispatch dynamique.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/mod.rs` (les bras de `CallSites`), `crates/2-sema/axle_sema/src/hir_checks/traits/` (l'absence de porte).

**Docs** : `.claude/docs/sema/transforms/async-lowering.md` (« every Call of an async fn »).

**Repro** : `trait T { fn work() : i32 }`, impl async dans `C`, `let s : T = c; await s.work();`.

**Garde** : si la forme est refusée — une porte de conformance qui l'énonce ;
si elle est acceptée — un sample compile_pass qui épingle la réécriture.

**Sévérité** : 🟢 (appel à mauvaise signature via dispatch dynamique).

**Dépendances** : aucune.

### §440 — Des awaits dans des positions eager non descendues atteignent la machine en suspensions inline non documentées 🟢

> **À reconfirmer :** la forme atteint la machine non segmentée (tracé) ; le
> lowering inline peut très bien la lowering correctement — c'est l'absence de
> garantie écrite/testée qui est le finding.

`child_exprs_mut` expose les positions eager : binaires, args d'appel,
`Assign{value}`. Mais quatre positions échappent à la descente et à toute porte
async_check : la cible d'une affectation (`arr[await g()] = v` — l'index est
dans le lvalue), la valeur d'un `Compound` (`x += await f()`), les expressions
`Block`, `Spawn`. Toutes atterrissent en « inline suspension », mécanisme que
la doc et le codegen ne garantissent que pour les opérandes *paresseux*
(ternaire, match, `&&`/`||`/`??`), avec tests.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/normalize.rs` (`child_exprs_mut`).

**Docs** : `.claude/docs/sema/transforms/async-lowering.md` (§ inline).

**Repro** : `async fn f(a : i32[], g : Future<i32>) { a[await g] = 1; }` —
attendu : un refus typé, ou un sample qui épingle le codegen.

**Garde** : deux samples (lvalue-idx, compound) ; ou resserrer
`child_exprs_mut` pour descendre aussi les cibles d'affectation.

**Sévérité** : 🟢 (forme non garantie, pas de défaut runtime prouvé).

**Dépendances** : aucune.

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

### §442 — `realloc_idiom` dépose `range.hi` comme « preserved » sans vérifier `range.lo == 0` 🟢

> **À reconfirmer :** aucune faute mémoire tracée — la garde codegen compare
> `preserved` comme borne haute d'index, la bonne quantité ; l'écart est le
> definedness des octets `[0..lo]` et la sémantique du stamp.

`copy_between` dépose `preserved = range.hi` sans inspecter `range.lo`. Pour
une copie bulk `dst[2..8] = src[2..8]`, le stamp `HirReallocSource.preserved`
vaut 8 là où la copie supprimée préservait 6 éléments — le doc du stamp dit
« the element count the deleted copy preserved ». Un futur consommateur de
`preserved` comme compte (et non comme borne) se trompera de `lo` éléments ;
`range.lo` n'est jamais lu dans le dossier.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/idioms/realloc_idiom/places.rs` (`copy_between`).

**Docs** : le doc du stamp `HirReallocSource`.

**Garde** : refuser `lo != 0` dans `copy_between` (une copie décalée n'est pas
le préfixe que realloc préserve) ; test `dst[2..8] = src[2..8]` non reconnu.

**Sévérité** : 🟢 (doc du stamp contredite par le code).

**Dépendances** : §325 (le même idiom, côté repli).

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
> la même asymétrie que §444 : deux des trois refus voisins existent, le
> troisième non.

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

### §447 — `normalize` : « the ONLY await shape » contredit par son propre code 🟢

Le `//!` du module affirme qu'après la passe la seule forme d'await est
l'assignation segmentée. Le code du même fichier retourne `Vec::new()` pour les
opérandes paresseux, les cibles d'affectation, `Compound`, `Block` — et la
page `async-lowering.md` documente explicitement l'exception « lowered
**inline** ». Les deux sources du dépôt se contredisent, et le commentaire de
module — lu en premier par quiconque audite la passe — décrit un invariant
faux.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/normalize.rs` (l'en-tête).

**Docs** : `.claude/docs/sema/transforms/async-lowering.md` (§ inline).

**Garde** : réécrire l'en-tête — « the only *segmented* shape ; lazy-operand
awaits stay inline per the transform doc ».

**Sévérité** : 🟢 (doc de module mensongère).

**Dépendances** : §440 (la descente incomplète).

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
| `§364` | ouvert, réduit aux cases `Shared<U>[]` | Mesure ci-dessous : 800 010 allocations / 10 libérations (`Shared<Big>[]` réécrit). Le local `malloc<Big>(2)` réécrit et le champ `Big[]` sont corrigés (gardes `ALLOC_BALANCED`) ; le littéral n'a pas été remesuré. |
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
