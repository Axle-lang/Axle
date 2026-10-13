# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

## §280 — La libération d'un handle abandonné est un ensemble *must*, donc elle laisse fuir ce qu'un chemin seul abandonne 🟡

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

**Garde** : `invariants.rs::a_conditionally_handed_on_handle_is_not_cancelled`
épingle le non-stamp (avec un abandon inconditionnel en contre-épreuve de
non-vacuité), et
`compile_pass/concurrency/task_handle_stored_on_one_path_is_left_to_its_owner.axle`
en est la forme exécutable.

## §281 — Deux trous que la revue du langage a laissés ouverts 🟢

**Rien ne compile les exemples de `docs/src/`**, alors que la page de visite promet
qu'ils « compile as-is ». `axle_doccheck` résout les liens, les ancres et les
chemins cités, jamais le code : un bloc `fn main` qui a cessé de compiler ne
rougit nulle part. Le corpus des échantillons est la seule vérification, et il ne
lit pas `docs/`. Le seul remède praticable est un passage qui extrait les blocs
Axle des pages et les compile — l'équivalent, pour la doc utilisateur, de ce que
`tests/samples` fait pour le langage.

**Le lexer réserve des mots sans contexte** — `of`, `malloc`, `free`, `type`,
`drop` sont dans `crates/1-frontend/axle_lexer/src/keywords.rs` et refusés comme
identifiants, sans que la grammaire les exige tous à ces places. Un identifiant
que rien ne réclame est une dépense que l'auteur paie pour rien, comme le
`volatile` retiré.

**Garde** : un bloc `fn main` par page qui compile dans le corpus, et un mot
réservé qui n'apparaît dans aucune production de la grammaire qui le refuse.

### 0.0. Kernel L0 / couche de faits partagés — résidus ouverts

Ce qui survit de la refonte « mécanique générique en couche L0 » :

- **Un `T[]` de frame de coroutine fuit à l'annulation, et le combler coûte un
  discriminant ABI** 🟢 — vérifié : les trois formes que le descripteur de
  teardown sait libérer (`string`, `Shared<T>`, objet possédé — `AsyncDropKind`
  → `ASYNC_DROP_*` → l'arm `ResultDrop` du runtime) sont *délibérément* les
  seules, et le code le dit à quatre endroits. Un champ `T[]` tombe plus mal que
  « non couvert » : `release_nulling::released_field` ne reconnaît pas
  `FreeArray` / `DropArray`, donc le walk `HandedOn` lit la libération comme une
  **cession** et *retire* l'entrée. Un `T[]` de frame n'est ni décrit, ni remis à
  zéro.

  **La correction ne tient pas dans le mot pointeur du descripteur.** Elle demande
  la marche par élément (`ArrayElementCleanup`), la conscience de l'en-tête
  (`base = ptr − taille d'en-tête`) et une libération par palier — qu'aucune des
  trois primitives ne sait faire, et qu'aucun symbole runtime ne sait non plus
  (le seul voisin, `HUGE_FREE`, veut base et taille calculées par l'appelant).

  **Forme proposée, sans nouveau symbole runtime** : un quatrième genre
  `ASYNC_DROP_ARRAY` ; sema le pose en reconnaissant `FreeArray` / `DropArray`
  sur un champ de frame (ce qui suffit à défaire le walk `HandedOn`) ; codegen
  met dans le mot `dtor` un pointeur vers un **thunk `extern "C"`** dont le corps
  est exactement `lower_free_array_ptr` — c'est la forme que le descripteur
  emploie déjà pour `Owned` / `Shared` (un dtor résolu) — et le runtime n'exécute
  que `if !ptr.is_null() { thunk(ptr) }`. Coût : un discriminant, une arm runtime,
  une montée de schéma (le champ est sérialisé) et la reconstruction des quatre
  staticlibs.

  **Garde, et le piège** : `--alloc-stats` **ne peut pas être l'oracle** — la
  redirection ne réécrit que le module utilisateur, donc après la correction la
  libération est faite par le runtime, non comptée, et le compteur annonce une
  fuite *même quand le bug est réparé*. Ce qui reste observable dans le corpus
  est la moitié « pas de double libération, bonne valeur » ; la fuite se mesure en
  RSS sur un gradient de nombre d'annulations, hors processus.

  **Même trou, même `of_value`** : un `Future<T[]>` au résultat écarté, l'élément
  d'un `join`, un `SpawnResult::Discarded` — les trois passent par
  `AsyncDropKind::of_value`, qui rend `None` pour un tableau.

  **Décision à prendre** : l'ajout du discriminant est un changement d'ABI — il
  attend un go, pas un agent.

---

### 141. Un `Shared<T>` produit par un appel et jamais lié n'est jamais décrémenté 🟡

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

Le handle rendu par `make()` n'a pas de nom, et le compte n'est rendu qu'à
un nom : `handle_decl` pose le `RefcountDec` de sortie à la déclaration d'un
local `Shared`. `own_arg_temps::needs_a_name` ne nomme qu'un tableau ou un
`HeapOwned`, `materialize_temps` qu'une `string` — rien ne nomme un handle
fort. `--alloc-stats` le montre : `frees=0`, le tampon `vox` du `Store` n'est
jamais libéré parce que son destructeur ne court jamais. Une fuite, jamais une
double libération.

**Pour le fermer** : nommer aussi un handle fort non lié — `needs_a_name`
étendu à `is_strong_refcounted()`, et la position receveur (l'argument 0 d'un
appel de méthode, vu à travers `CastKind::SharedPayload`) lue comme une
position d'argument. Le local minté est un init frais : `rc::classify_init`
lui donne son compte, `handle_decl` son dec. **Garde** : le repro en
`compile_pass`, `EXPECTED_EXIT: 5` + `ALLOC_BALANCED`.

---

### 122. Un local réaffecté laisse l'objet de sa déclaration sans destructeur 🟡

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

Quand un `Tracker` porteur d'un `drop()` utilisateur est résident de l'arène,
le local réaffecté reçoit un `StackDtor` **de sortie de portée** qui s'exécute
sur ce que le local contient *au moment de sortir* — le dernier objet — alors
que chaque objet de l'arène a déjà enregistré le sien. L'objet de la
**déclaration** n'a donc aucun chemin qui le détruise : la réaffectation
libère les suivants, la sortie de portée libère le dernier, et le premier
tombe entre les deux.

**Repro, et il est vérifié sans rien exécuter de plus** :
`tests/samples/compile_pass/concurrency/arena_across_suspend.axle` construit
huit `Tracker` — quatre par tâche, la déclaration puis les trois
réaffectations — et son `ctr.hits != 6` passe, donc exactement deux destructeurs
manquent, un par tâche. Ce qui reste à établir est *lequel* : l'entrée n'affirme
pas que c'est la déclaration, elle rapporte le compte.

La forme est déjà écrite dans
`tests/samples/compile_pass/memory/arena_runs_user_destructor.axle:26-30`, qui
nomme le `StackDtor` de sortie de portée sur un local réaffecté comme le second
mode d'échec qu'il surveille — sans que son propre compte l'épingle.

**Pourquoi ça ne disqualifie pas le garde de l'arène par tâche** : ce garde
distingue un rewind légitime d'un rewind étranger par la valeur de `ctr.first`
(sortie 3), pas par `hits`. Le compte de destructeurs y est un témoin
secondaire, et c'est pourquoi la fuite n'a pas été vue plus tôt.

**La garde à poser** : un échantillon qui attend **huit** destructeurs pour
huit constructions, dans la forme ci-dessus. Il doit se voir rouge aujourd'hui.

---

### 108. Un handle dont l'index sort en `i64` garde sa place de registre 🟢

```axle
fn ask(sock : Socket, path : string) : Wire ! IOException {
    let inp : SocketInputStream = sock.getInputStream();
    return new Wire(inp.rawHandle(), false);   // l'index survit à `inp`
}
```

`rawHandle()` rend l'index du registre comme un `i64`, et rien dans le HIR ne
suit un nombre : le `Wire` le lit après la sortie de `ask`. `drop_insertion`
retire donc la libération de `inp` (`Withheld::HandleIndexEscaped`) — la rendre
à cet endroit, c'est ce que le lecteur relit ensuite, et un index recyclé fait
reconstruire deux fois la même `Box` (SIGSEGV, mesuré sur
`net/http_loopback_pipelined_two_messages.axle`).

Le prix est une place de registre par flux, jamais rendue. `std/net/httpxchg`
construit deux `Wire` par échange, donc deux places par requête servie — c'est
le comportement d'avant l'auto-fermeture, pas une régression, mais c'est une
fuite que le reste de la passe sait maintenant éviter.

**Pour le fermer** : que le `Wire` *porte* la propriété au lieu de porter un
nombre. Deux formes possibles — un `Wire` qui prend le flux lui-même (`own
SocketInputStream`) et devient le nom que la passe suit, ou un `i64` typé dont
la construction est un transfert que `moved_out` reconnaît. La première est la
moins coûteuse : elle n'ajoute aucun fait, elle rend un nom à une valeur qui en
avait perdu un.

Garde : `handle_release_hir::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
compte les libérations de `ask` — une, pas deux, pas zéro. Une correction qui
rend la place au bon moment doit faire passer ce compte à deux et rester verte
sur l'échantillon réseau.

---

### 107. Un `finally` retient ce que le `try` a reçu, même pour une classe qu'aucune clause n'accepte 🟢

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

`--alloc-stats` : `frees=0`. Le plancher d'un site levant est désormais le
`try` le plus proche **qui accepte ce que le site lève**
(`drop_insertion::unwind_reach`), sauf qu'un `try` portant un `finally` reçoit
tout : le `finally` s'exécute en sortant et peut relire ce qui est sous le
plancher.

**C'est requis, et cette entrée disait le contraire.** Elle proposait de séparer
le verdict par arête : un `finally` ne vaudrait `Caught::Anything` que pour le
`throw`, la liste rejouée d'un **site d'appel** passant « après
`emit_finallies_above_depth` ». C'est faux, et c'est mesuré. La liste rejouée
d'un site d'appel part sur l'arête qui **entre** dans la chaîne de dispatch, et
le `finally` du `try` qu'on quitte s'exécute dans le bloc de rethrow où cette
chaîne se termine — donc après elle. Seuls les `finally` des constructions
*à l'intérieur* de la portée visée sont émis plus tôt, par le routage lui-même.
Verdict relâché pour l'arête d'appel, le tampon du repro est libéré sous le
`finally`, qui relit des pages démappées — violation d'accès, mesuré, sur un
tampon de tier mmap.

**État établi, et la forme qui ferme.** La fuite est réelle et tracée : la
libération d'un site levant porte les portées `[floor..]`, et le chemin de sortie
de frame (`emit_unwind_propagation` → `steps::emit` → `emit_failure_exit`)
n'émet aucune décrémentation de local possédé — `buf` n'est libéré nulle part.

Ce qu'il faut est donc une libération **par site**, après le dernier `finally` du
chemin : un **landing pad** — un slot de sélection par frame portant un `finally`,
un store par site levant, un bloc par site, un `switch` au rethrow. Coût : le
`switch` entier existe déjà dans le kernel (`TagSwitch`), donc aucune construction
IR neuve. L'alternative, une continuation par site, oblige à ré-émettre le corps
du `finally` et la chaîne de dispatch une fois par site levant — `O(N·(C+1))` blocs
au lieu de `O(C)`.

**Ce qui bloque** : les deux entrées de cette forme n'existent que là où les
portées sont connues — la liste retenue (`[0..floor]`, à bâtir dans
`walker_ops`) et le `floor` lui-même, que `floor_for` calcule mais que l'arête ne
porte pas. Les deux vivent dans `drop_insertion/`, et codegen les re-dériverait
en violation de la règle du pipeline.

**Subtilité à ne pas manquer** : la libération retenue n'est due que si
l'exception **quitte la frame** — un rethrow qui route vers un `try` englobant ne
doit pas la faire tourner, ce handler lisant sous son propre plancher. Le
sélecteur se consomme donc là où `rethrow_exception` ne trouve pas de portée
englobante.

Garde : `unwind_floor_reach::test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts`
épingle aujourd'hui `frees == 0` avec un tampon **mmap** — c'est-à-dire une fuite
*délibérée* : un plancher qui bouge fait faulter le `finally` au lieu de relire de
la mémoire libérée. Elle reste verte et inchangée ; après la correction, elle doit
lire `frees == 1` avec le même code de sortie.

### 103. Une sortie retient les opérandes d'un appel — mais sur le repro de cette entrée, la rétention est **requise** 🟡

Une sortie retient l'opérande d'un appel sauf quand une propriété du **résultat**
prouve qu'il n'atteint le stockage d'aucun d'eux : un scalaire, un `Unit`, ou une
`string` qu'un producteur prouvé vient d'allouer. Un receveur est un opérande
comme un autre, donc `let h = new Holder(); return h.field();` retient `h` — et
sur un `Holder` à champ `i8[]`, `--alloc-stats` compte 3000 allocations pour zéro
libération.

**Le repro ne demande pas ce que l'entrée croyait.** `field()` rend `self.buf` :
le résultat **est** le stockage de l'opérande, donc le retenir n'est pas une
précaution, c'est la seule lecture correcte. Élaguer `h` libère `h.buf` par le
destructeur synthétisé du `Holder`, alors que l'appelant `a` le libère aussi —
double libération. Le corpus le pinçait déjà :
`ownership/getter_result_relayed_through_a_local.axle` a littéralement cette
forme, et son en-tête dit que `return h.field()` était **sûr parce que** l'ensemble
de sortie voit `h` ; `returned_field_of_a_borrowed_arg_outlives_the_call.axle` dit
la même chose de l'autre côté.

**Et les deux gardes de l'entrée sont la même forme.** La moitié à tenir
(`return l.get(0) ?? ""` sur un conteneur emprunté) et la moitié à fermer (le
repro) sont toutes deux « une projection d'un conteneur local rendue à
l'appelant », avec les octets dans le résultat. Toute règle qui élague l'une
élague l'autre : elles ne peuvent pas tenir ensemble.

**Ce qui manque vraiment — une dépendance.** Le cas qu'un fait de *dépendance*
(« de quoi le résultat est fait ») fermerait sans risque est le **producteur
frais** de forme `finish()` : un `i8[]` bâti neuf qui ne lit aucun paramètre. Rien
ne calcule ce fait aujourd'hui — l'essai de preuve de fraîcheur (`ReturnedStorage`)
a été retiré, et il ne répondait de toute façon pas à la bonne question. Le
receveur est exactement où les deux divergent, et `rawHandle()` le viole sans rien
aliaser. Décision écrite dans
`.claude/docs/memory/ownership/escape-analysis.md`.

**Ce que le repro perd par ailleurs n'est pas le tampon, c'est l'objet** — le
`Holder` lui-même. Le récupérer demande un **transfert de champ** (son teardown
saute la libération du champ, puis l'objet est libéré), pas un fait de dépendance :
une conception à part, hors du ressort de cette règle.

**Garde** : l'entrée demandait un `ALLOC_BALANCED` sur le repro — il ne peut pas
passer, et il ne *doit* pas : la mesure `3000/0` est celle d'une rétention correcte.
Ce qu'il faut est un échantillon sur un producteur frais (là le fait est
implémentable et sain), et les trois échantillons d'ownership existants sont le
falsificateur : forcer `result_may_name_an_operand` à `false` sur `i8[]` doit les
faire rougir.

**Note pour qui reprendra `collectors.rs`** : son commentaire affirme qu'un fait de
dépendance « ferme les cas qui restent », ce que ce constat qualifie — pour une
projection, il n'y a rien à fermer.

### 174. Le résultat d'une entrée de `Thread` qu'aucune libération ne couvre fuit 🟡

Les `T[]`, les structs à destructeur et les classes handle du stdlib sont
libérés par le thunk, via `HirSpawn::result_release` (`HandedRelease::Handle`
pour la classe handle : le `__release` natif, résolu depuis
`HirProgram::stdlib_handle_teardowns`).

**Le trou de `SoleOwner` reste réel** pour les résultats `string` et objet
possédé : `CalleeVerdicts::from_stamps` exclut `SoleOwner`. Le chemin *escape*
construit déjà `sole_owner_fids` (`!Unproven`, donc `FreshAlloc` **et**
`SoleOwner`) ; le même fait fermerait ce trou.

**Formes laissées en fuite, chacune délibérément** (une libération fautive serait
un double free — `handles::release` reconstruit un `Box`) :

- un **tuple à champs possédés** : aucune arm de `release_of`, et
  `AsyncDropKind::of_value` rend `None` pour un `Tuple` ;
- un **retour d'alias** (`return p;`) : provenance `Unproven`, et c'est le refus
  qui évite le double free ;
- une entrée par **slot de trait ou valeur de fonction** : pas de propriétaire
  unique résolu (et E0748 refuse une valeur de fonction) ;
- une entrée **`async fn`** : après abaissement c'est un `CoroCreate`, que
  `launched_hands_over` refuse, et `of_value` ne pèle pas un `Future<T>`.

**Garde** : pas de marqueur `ALLOC_BALANCED` — le slot du handle est minté et rendu
*dans la staticlib*, que le compteur ne voit pas (il lirait `0`). À la place : un
test sema (`result_release == Some(Handle(_))`) et un test d'IR (le thunk appelle
`…AtomicI32___release` exactement une fois, avec plancher de non-vacuité).

**Résidu assumé** : l'appel de libération est émis **sans** poll d'exception
post-appel, comme `dtor::emit` — le shim `__release` est documenté comme ne
levant jamais.

### 226. Le tampon `message` d'une exception attrapée n'est libéré par personne — et le fermer demande *deux* décisions 🟡

`axle_exception_free` (`crates/4-runtime/axle_runtime/src/exception/free.rs`) ne
fait qu'un `free` de l'objet : une classe d'exception dont un champ `string`
possède son tampon le laisse fuir à chaque levée **attrapée**. Le nettoyage d'un
`catch` à binding possédé (`hir_codegen/exceptions/dispatch.rs`,
`emit_caught_exception_free`) ne passe que l'objet à la porte runtime — aucune
libération de champ nulle part.

**Repro** : `tests/samples/compile_pass/concurrency/async_frame_string_thrown_is_caught_whole.axle`
avec `--alloc-stats` — une allocation, zéro libération.

**Deux bloqueurs, tous deux nécessaires — l'entrée n'en annonçait qu'un.**

1. **Sema : le fait n'existe pas pour cette classe.** Le seul store est
   `self.message = m` sur un paramètre de constructeur **emprunté**, donc
   `owned_string_fields` rend `Wrote::Borrowed` et le champ n'est jamais confirmé
   possédé — pas de destructeur synthétisé, et ctor-inline ne s'applique pas (une
   `string` n'est pas une feuille arithmétique pure). Couvrir la classe demande de
   traiter la `string` d'un constructeur d'exception comme **transférée** (le
   paramètre `own`, ou un cas dédié) : ce n'est pas local — la classe gagne un
   destructeur, le verdict `moved_out` de l'argument change, et les sites
   `new E(x)` s'y ajoutent. C'est une décision sémantique.
   À noter : le fait est **recalculé deux fois** dans sema (`synth_dtor`,
   `drop_insertion/field_plan`) et n'est pas porté par le programme, donc codegen
   ne peut pas le lire — `owned_string_array_fields` est le modèle de ce qu'il
   faudrait persister.

2. **Runtime : les deux provenances ne peuvent pas s'accorder en codegen.** Une
   exception levée par le **programme** possède son tampon ; une exception levée
   par le **runtime** pointe dans le `MESSAGE_BUF` par thread, qui lui appartient
   et qu'il recycle. Le seul discriminant est « ce pointeur est-il le placeholder
   par thread ? » — un test que **seul le runtime** sait faire, et qu'il fait déjà
   (`free_exception` saute le placeholder *objet*). Une libération émise depuis le
   stamp sema seul libérerait donc le `MESSAGE_BUF` de tout `catch` sur un
   placeholder.

**La plus petite forme saine** : persister le fait sur le programme (à la manière
d'`owned_string_array_fields`), et router la libération par **une porte runtime**
— un `axle_exception_free_owned_message(ptr, has_owned_message)` qui garde le
test de placeholder là où il peut être fait, libère le `message` puis l'objet, et
ne fait rien sur le placeholder. Cela demande un symbole ABI neuf (CONV-005) :
c'est une décision, pas un agent.

**Résidus, à dire dans la conception** : un `catch e : Base` recevant un `Derived`
dont le champ *propre* est possédé manque ce champ (la clé est la classe de la
clause) ; une classe sans stamp ne libère rien. Ce sont des fuites, jamais des
libérations fautives.

**Garde** : `ALLOC_BALANCED` sur le sample ci-dessus — **pas ajoutable
aujourd'hui** (le déséquilibre est réel : 1/0, le marqueur rougirait), et à
ajouter avec la correction. Une fois la libération posée, le compte doit tomber
juste : le tampon de chaîne est compté des deux côtés.

**À côté, deux choses lues au passage** : la prose d'`alloc_balanced.rs` et de
`class_string_field_is_released_once.axle` dit qu'un échantillon « string » ne
peut pas s'équilibrer parce que le compteur ne couvre pas l'allocation — or la
paire du pool de chaînes *est* dans la redirection ; et `owned_string_fields` est
recalculé deux fois au lieu d'être persisté.

### 177. Sur Windows, la pile de contextes d'activation est partagée entre les tâches d'un porteur 🟢

La bascule de tâche (`stack/switch/x86_64_win64.rs`, `aarch64_win64.rs`)
échange la pile et les bornes du TIB, pas `TEB.ActivationContextStackPointer`.
Un appelé FFI qui fait `ActivateActCtx`, se suspend (une tâche qui se parque)
avant `DeactivateActCtx`, pendant qu'une autre tâche du même porteur active et
désactive son propre contexte, voit un cookie de désactivation qui ne
correspond plus (`STATUS_SXS_*`, exception de désactivation invalide).
`FlsData` n'est pas échangé non plus, **par choix** (documenté dans l'en-tête
de `x86_64_win64.rs`) : une tâche n'est pas une fibre.

**Ce qui bloque** : l'offset du mot dans le TEB doit être établi depuis une
source qui fait foi (PDB de `ntdll`, `dt ntdll!_TEB`) pour x64 **et** ARM64
avant que les bras de bascule ne l'échangent, et il faut une
`ACTIVATION_CONTEXT_STACK` par tâche.

**Garde** : un test de bascule Windows qui pose une sentinelle dans ce mot du
TEB sur un contexte et vérifie qu'elle fait l'aller-retour, comme
`test_switch_moves_the_tib_with_the_stack_pointer`.

---

### 227. Les tests d'`axle_stdlib` deadlockent quand le harnais les exécute en parallèle 🟡

`native::concurrent::locks::tests::test_a_waiting_task_holds_the_lock_across_the_owner_release`
ne rend jamais la main en exécution parallèle — le défaut du harnais. Les dix
threads `axle-carrier` du pool et le thread principal sont **tous** parqués en
`futex_do_wait`, à 0 % de CPU : ce n'est pas un test lent, c'est un blocage
mutuel entre le pool de carriers et le verrou du test.

La conséquence dépasse le test : `cargo test --workspace` **pend**, donc la CI
pend, et le verrou de build de cargo reste tenu tant que personne ne tue le
processus. En `--test-threads=1`, le même binaire passe : 152 tests, 6,29 s,
rc=0. Le test suspect, lancé seul, passe aussi — c'est bien l'exécution
concurrente qui bloque.

Le deadlock est apparu après plusieurs exécutions vertes du même binaire, donc
il dépend de l'ordonnancement ; rien ne garantit qu'il se déclenche à chaque
fois, ce qui est pire : une CI qui pend une fois sur deux se lit comme une
infrastructure lente.

**Repro** (borné, sur un binaire de test déjà construit) :
`timeout 75 target/debug/deps/axle_stdlib-<hash>` → rc=143, 151 tests sur 152
rapportés, le dernier jamais ; `timeout 120 … --test-threads=1` → `ok. 152
passed; 0 failed`.

**Ce qui bloque** : savoir qui attend quoi. Le pool de carriers est démarré par
un test et partagé par les suivants ; il faut nommer la ressource qu'un test
laisse tenue ou parquée et que le suivant attend.

**Garde** : le binaire de tests d'`axle_stdlib` doit terminer en parallèle dans
un temps borné — c'est le mode par défaut du harnais, et rien ne le tient
aujourd'hui.

---

### 237. `E0508` est mort dans le pipeline 🟡

**`E0508` ne peut pas se déclencher**, et ce n'est pas une fixture qui manque :

- il n'est émis que par `Tracker::emit_refcount_imbalance`, dont les deux compteurs
  ne sont alimentés que par les nœuds `RefcountInc` / `RefcountDec` ;
- ces nœuds sont insérés par `refcount_balance` et `drop_insertion` ;
- or `ownership::check` — le seul appelant du tracker — est la **première** ligne de
  la table des checks bloquants (`checks_schedule.rs:107`), et ces deux passes en
  sont les lignes suivantes (`:137`, `:145`).

Les compteurs sont donc vides pour toute fonction et `r != d` ne peut jamais tenir :
le code est vivant dans le catalogue et mort dans le pipeline.

**À trancher** : réordonner (`ownership::check` après `refcount_balance` et
`drop_insertion`) — et mesurer alors ce que le check se met à refuser, car il n'a
jamais tourné — ou retirer le code et son émission comme vestige. `sema/pipeline/overview.md` montre
l'ordre réel (`ownership::check` avant `refcount_balance` / `drop_insertion`) sans
dire que `E0508` y est inatteignable.

**Garde** : une fixture `E0508` ne peut exister qu'après la décision.

## §282 — Un refus de nom de bibliothèque est re-décidé par chaque pré-passe 🟢

`type_declarations` prend **une fois** le verdict « ce nom est refusé » (E0003 : une
classe de l'utilisateur qui reprend un nom de la bibliothèque). Les pré-passes
`method_tables`, `preregister_signatures` (`on_class` / `on_struct`) et
`field_layouts` appellent ensuite `lookup_type(name)`, qui rend l'id **de la
bibliothèque** pour un nom refusé : la table de méthodes de l'utilisateur est
installée sur la classe de la bibliothèque. E0003 arrête le programme, donc l'effet
est des diagnostics en cascade ; le prochain appelant n'aura pas cette chance.

**Repro** : `class Console { pub fn x(self) : i32 { return 1; } }` — lire les
diagnostics après E0003.

**Garde** : un test sema vérifiant que la table de méthodes de l'id de la
bibliothèque est inchangée après un refus ; le correctif est de garder chaque
pré-passe par `ctx.naming.ids.type_name_refused(name)` ou de les faire passer par
`declared_type_id`.

## §283 — Un refus nommé survit à la spéculation à un seul des sept sites 🟡

`Parser::with_speculation` garde les erreurs *signposted* d'un essai qui échoue
sur une erreur signposted, mais seul `parse_paren_or_tuple_or_lambda` agit sur
l'`Err` rendu. Les autres appelants (`for … of` ×3 dans `statements/loops.rs`,
`prefix.rs`, `expressions/mod.rs`, `annotations.rs`) font `if let Ok` et
retombent sur la branche suivante : la faute nommée est gardée **et** la branche
de repli ajoute son « expected ».

**Repro** : un `?` en position de propagation dans le corps d'un `for x of xs { … }`.

**Garde** : un test de parseur comptant les erreurs ; le correctif est un type
`Speculation::{NoFit, Refused(e)}` que l'appelant ne peut pas ignorer — à mesurer
contre `a < b > (c)` avant de généraliser, où un repli est légitime.

## §284 — Un nom de prélude déclaré par une crate le masque pour toutes les autres 🟡

`declared_type_names` est un seul ensemble sur **toutes** les crates d'un
workspace et le prélude n'est matérialisé qu'une fois : une dépendance qui déclare
`class Console` rend `Console` introuvable dans une crate qui ne l'a ni déclaré ni
importé.

**Repro** : un workspace de deux crates, la dépendance déclarant `class Console`, le
binaire utilisant le `Console` du prélude.

**Garde** : un test d'intégration à deux crates ; le correctif est que la
déclaration d'une crate masque le prélude dans *sa* vue des noms, sans sauter la
matérialisation.
