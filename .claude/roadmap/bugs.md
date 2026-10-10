# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

---

### 0.0. Kernel L0 / couche de faits partagés — résidus ouverts

Ce qui survit de la refonte « mécanique générique en couche L0 » :

- **Un `T[]` de frame de coroutine fuit encore à l'annulation** 🟢 — le
  descripteur de teardown (`HirFunction::async_frame_drops`) couvre les trois
  formes dont le runtime sait libérer une seule valeur : `string`, `Shared<T>`,
  objet possédé. Un champ `T[]` n'y entre pas, parce que son tampon porte un
  en-tête `[capacity|length]` qu'aucune des trois primitives ne connaît —
  `release_nulling::released_field` ne reconnaît pas sa libération. C'est une
  fuite, jamais une libération fautive.

  Pour le fermer : une quatrième forme portant l'offset de l'en-tête et la
  disposition par élément (`ArrayElementCleanup`), ce qui revient à faire
  traverser au runtime la même marche par slot que `lower_free_array` émet.
  Garde : un `T[]` vivant à travers une suspension, la future annulée, RSS
  mesuré sur un gradient de nombre d'annulations — le compteur `--alloc-stats`
  ne voit pas les `free` du runtime, qui n'est pas dans le module que la
  redirection réécrit.

---

### 142. Deux liaisons utilisateur d'un même symbole C non catalogué, à deux signatures, échouent au link 🟢

```axle
@link(symbol = "strlen")
extern "C" fn len64(s : string) : i64;
@link(symbol = "strlen")
extern "C" fn len32(s : string) : i32;
```

Le codegen déclare la seconde liaison sous un nom suffixé (`@strlen.1`) : c'est
la voie qui départage deux surcharges d'une méthode stdlib partageant un radical
mangué. Pour deux liaisons utilisateur, le suffixe ne résout rien et le
programme échoue au link, sans position. E0764 ne couvre que les symboles du
catalogue `abi::runtime_fn`.

**Pour le fermer** : une règle de sema qui compare les formes marshalées des
liaisons natives *utilisateur* liant un même symbole non catalogué (les
surcharges stdlib restant exemptées par leur module), et refuse la seconde avec
son `Span`. **Garde** : ce repro en `compile_fail`.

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

**Pour le fermer** : une libération qui court *après* le `finally`, sur le
chemin où l'exception quitte la fonction. Le bloc de rethrow est partagé par
tous les sites du corps du `try`, donc il ne peut pas porter une liste par site :
la libération doit être atteignable site par site, ce qui demande une autre
forme d'arête de déroulement que celle que codegen émet aujourd'hui — une
continuation par site, ou un modèle de landing pad.

Garde : `unwind_floor_reach::test_a_finally_keeps_the_floor_for_a_class_no_clause_accepts`
épingle le `0` avec un tampon **mmap** : un plancher qui bouge fait faulter le
`finally` au lieu de relire silencieusement de la mémoire libérée. Rouge mesuré
sous la correction que cette entrée proposait.

---

### 103. Une sortie retient les opérandes d'un appel dont le résultat peut les atteindre 🟡

```axle
class Holder {
    buf : i8[];
    constructor() { self.buf = malloc<i8>(64); }
    pub fn field(self) : i8[] { return self.buf; }
}

fn viaHolder() : i8[] {
    let h : Holder = new Holder();
    return h.field();
}

fn main() : i32 {
    for (r of 0..3000) { let a : i8[] = viaHolder(); }
    return 0;                  // --alloc-stats : allocs=3000 frees=0
}
```

Une sortie retient l'opérande d'un appel sauf quand une propriété du **résultat**
prouve qu'il n'atteint le stockage d'aucun d'eux : un scalaire, un `Unit`, ou une
`string` qu'un producteur prouvé (`OwnedStringProducers`) vient d'allouer. Tout le
reste les retient — `i8[]`, un objet possédé, un `Shared<U>`, un `T | null`, un
pointeur brut, une `string` non prouvée — et un receveur est un opérande comme un
autre : `h` est retenu, et la rétention est une fuite (~80 octets par appel ;
mesuré en écrivant un md5, où `return hasher.finish()` perdait le bloc du hasher à
chaque appel).

**Pourquoi les deux verdicts de l'appelé ne suffisent pas.** La preuve de
fraîcheur a été essayée et retirée : `ReturnedStorage` répond « le résultat
*est*-il le stockage de cet opérande » ; elle ne répond pas « le résultat
survit-il à la libération de cet opérande ». Le receveur est précisément
l'endroit où les deux divergent :

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` fabrique un flux frais — verdict `FreshAlloc`, le résultat
n'est pas `sock`. Élaguer `sock` sur ce motif ferme la socket à la sortie, et
le `Wire` lit un descripteur fermé : `IOException` dans un programme qui n'en
avait pas (`net/http_loopback_pipelined_two_messages.axle`, intermittent).

Et la convention d'argument — « un paramètre emprunté ne peut pas être le
retour », puisque E0513 le refuse — dit qui possède la valeur passée, jamais où
vivent les octets qui reviennent : `fn firstOf(l : ArrayList<string>) : string
{ return l.get(0) ?? ""; }` rend un élément que `l` détient encore. La sortie le
retient donc désormais : fuite, là où l'élaguer libérait la charge utile sous le
lecteur.

**Pour le fermer.** Il faut un fait de **dépendance** — ce dont le résultat est
fait — que rien ne calcule aujourd'hui. Un `rawHandle()` le viole sans rien
aliaser. Les deux pistes : le déduire (un constructeur dont aucun argument ne
vient du receveur), ou le déclarer sur la signature. À trancher dans
`.claude/docs/memory/ownership/escape-analysis.md`.

Gardes : `tests/samples/compile_pass/ownership/returned_element_of_a_borrowed_container_outlives_the_call.axle`
épingle la moitié que la sortie doit tenir (le conteneur reste vivant), et un
`compile_pass` marqué `ALLOC_BALANCED` sur le repro ci-dessus reste rouge.

---

### 174. Le résultat d'une entrée de `Thread` qu'aucune libération ne couvre fuit 🟡

Les `T[]` et les structs à destructeur sont libérés par le thunk
(`HirSpawn::result_release`). Fuient encore : une classe handle du stdlib (veut
`close` puis `__release`, pas `free`), un tuple à champs possédés, et toute forme
dont l'entrée ne prouve pas qu'elle cède la propriété (retour d'alias, paramètre
`own` rendu, entrée par slot de trait ou valeur de fonction, entrée `async fn`).

**Repro** : `Thread::run(openHandle).join();` en boucle, avec
`fn openHandle() : SomeStdlibHandle`.

**Ce qui bloque** : une libération de handle depuis le thunk
(`program.stdlib_handle_teardowns` existe, aucune variante de `HandedRelease` ne
la porte), et un fait « ce retour cède la propriété » plus fin que
`returns_fresh_alloc` (`CalleeVerdicts::from_stamps` exclut `SoleOwner`).

**Garde** : un cas `ALLOC_BALANCED` sur le repro handle.

---

### 226. Le tampon `message` d'une exception attrapée n'est libéré par personne 🟡

`axle_exception_free` (`crates/4-runtime/axle_runtime/src/exception/free.rs`) ne
fait qu'un `free` de l'objet exception : une classe d'exception dont un champ
`string` possède son tampon (`message` rempli depuis une chaîne construite, par
exemple `tag + "!"`) le laisse fuir à chaque levée attrapée. La libération d'un
`catch` à binding possédé (`hir_codegen/exceptions/dispatch.rs`, autour de
`:188-200`) devrait exécuter la libération des champs `string` possédés de la
classe avant `axle_exception_free` — comme le fait le destructeur synthétisé
(`HirProgram::owned_string_array_fields`, `synth_dtor`).

**Repro** : `tests/samples/compile_pass/concurrency/async_frame_string_thrown_is_caught_whole.axle`
mesuré avec `--alloc-stats` : une allocation, zéro libération.

**Ce qui bloque** : sema doit marquer les champs `string` possédés d'une classe
d'exception pour que le `catch` les libère ; sans cela le codegen ne peut pas
décider (CONV-001).

**Garde** : ajouter `ALLOC_BALANCED` au sample ci-dessus.

---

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

### 178. Un handle de tâche abandonné qui n'emprunte rien laisse fuir son résultat 🟡

E0769 refuse l'abandon d'un handle dont la tâche emprunte un local. Un handle
jamais attendu qui n'emprunte rien (sortie anticipée, `throw`, handle qui meurt
avec son frame) laisse encore fuir le résultat possédé (`string`, objet, `T[]`) :
le runtime n'a pas de primitive de « mort du handle », seul `.timeout(ms)` expiré
passe par `AbandonedOutcome`.

Le refus lui-même est plus faible que « non drainé sur tous les chemins » : le test
est « binding jamais relu avant une sortie » — toute lecture le règle. Restent hors
de sa portée : un `throw` à l'intérieur d'un `try`, un handle écrasé sans lecture,
un tableau de handles drainé en partie.

**Repro** (non exécuté) : `let h : Future<string> = spawn slow(label);` suivi d'un
`return` avant tout `await h`, `slow` attendant sur un canal ; `--alloc-stats`
montre le `string` jamais libéré.

**Ce qui bloque** : une primitive runtime d'abandon à la mort du handle, ou un
refus étendu (résumés de drain sous `try`).

**Garde** : le repro en `compile_pass` marqué `ALLOC_BALANCED`.

---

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

### 235. Une pile de portée vidée en trop rend `None` en silence 🟡

`ScopeStacks` (`hir_codegen/ctx/emit_state.rs`) tient quatre piles LIFO
(`loop_stack`, `try_catch_stack`, `finally_stack`, `cleanup_stack`) dont
l'équilibre **inter-fonction** est un `debug_assert!(is_empty)` — mais aucune n'a
de diagnostic d'**underflow** : un `pop` sur pile vide rend `None` en silence, là
où une erreur interne nommerait laquelle et où. Il n'y a pas d'`unwrap` de
production à corriger ; la question est de savoir si chaque chemin d'erreur *dit*
quelque chose. Un déséquilibre qui retire une portée en trop (un `pop` de plus
qu'il n'y a eu de `push`) est exactement le genre de bug qui se lit comme un fait
manquant en aval, jamais comme une erreur.

**Pour le fermer** : un `pop_*` typé qui rend `Result` (portée, pile) ou un
`internal_err` portant le nom de la pile, au lieu du `Vec::pop` nu.

**Garde** : un test qui vide une pile et attend l'erreur nommée.

---

### 236. Le `//!` d'`escape` n'énonce pas le contrat inter-passe dont dépend la promotion stack 🟢

`escape::collector` décide qu'une allocation passée en argument n'échappe pas
quand le paramètre callee est `Borrowed` / `Mutable` (seuls les `own` retiennent
l'argument). Sa correction repose entièrement sur une propriété qu'une **autre**
passe garantit — un paramètre `Borrowed` ne laisse pas son référent survivre à
l'appel. Si l'ownership-check laissait passer un callee `Borrowed` qui stocke son
paramètre dans un champ survivant, `escape` stack-promouvrait l'allocation du
caller et le callee lirait de la pile réutilisée. Aucun défaut observé ; c'est une
dépendance inter-passe à fort enjeu, **non écrite** dans le `//!` de
`hir_passes/memory/escape/mod.rs`, qui énumère pourtant les positions forçant
l'échappement.

La fixture qui l'épingle existe (`tests/samples/compile_fail/ownership/store_borrow_in_field.axle`,
E0513) ; ce qui manque est de l'écrire dans le `//!`, pour que tout
assouplissement de l'ownership-check sur les params `borrow` soit confronté à
cette passe. À préciser : la propriété est la **survie**, pas la non-mutation
(`self` et les params de classe sont écrits à travers, tous deux lus sur le même
`OwnershipKind`).

**Garde** : le `//!` nomme la dépendance, et la fixture ownership reste verte.

---

### 237. `E0508` et `E0509` sont vivants sans fixture `compile_fail` 🟡

`E0508` (déséquilibre de refcount — `__retain` / `__release` inégaux sur une
liaison) et `E0509` (`spawn fn(&local, …)` — capture de l'adresse d'un local du
caller) existent dans `error/code.rs` et n'ont **aucun** échantillon qui les
déclenche : un assouplissement involontaire de l'un des deux checks ne rougirait
nulle part — ni le corpus `compile_pass` (qui ne le déclenche pas) ni les tests
unitaires (qui testent la mécanique, pas le verdict end-to-end). C'est l'inverse
de ce que `compile_fail` doit garantir.

**Pour le fermer** : un `compile_fail` par code, avec son
`// EXPECT_ERROR: E0508` / `E0509`.

**Garde** : le décompte `comm -23` (catalogue `error/code.rs` − attendus
`tests/samples/compile_fail`) doit rester vide pour la famille borrow/move.

---

### 238. Deux faits de concurrence qu'aucun échantillon n'observe 🟡

- **Un entier négatif rendu par une tâche `spawn`ée.** Une seule dérivation
  (`concurrency/abi64_map.rs::abi64_encoding_of`) alimente la paire
  `widen_to_abi64` / `narrow_from_abi64` du kernel, et sa réciprocité est testée
  avec un témoin `i8` et un `i64` négatifs — mais **aucun** `compile_pass` ne fait
  revenir un entier **négatif** d'une tâche `spawn`ée pour vérifier que l'`await`
  rend exactement lui. Un signe perdu au passage ABI serait invisible.
- **Les cleanups de la cible dans le thunk.** Le thunk n'émet pas les cleanups de
  la fonction **externe** (correct : ils appartiennent à l'appelant) ; ceux de la
  **cible** (une `fn` spawnée avec ses `defer` et ses owned-strings) doivent
  s'exécuter sur le thread spawné. C'est probablement acquis — la cible est émise
  normalement, avec sa propre sortie — mais rien ne l'observe.

**Pour le fermer** : un `compile_pass` qui rend un négatif d'un `spawn` et
l'assère après `await` ; un `spawn` d'une fonction qui crée un owned-string, le
libère en `defer` et compte ses drops.

**Garde** : les deux échantillons ci-dessus.

---

### 239. Un discriminant d'enum peut être négatif, et le codegen ne le dit pas — à trancher par vérification

`stmt/drop_enum.rs:56-62` documente son champ `discriminant` comme
« non-negative and within the tag width : sema assigns discriminants in
`[0, 2^width)` », en ajoutant qu'une valeur hors de cette plage serait « an
upstream invariant breach, not a representable enum ». **C'est faux** :
`hir_builder/type_def/enum_.rs` contrôle le discriminant par
`limits::fits(discriminant, &backing)`, une borne sur le **backing** — un backing
signé (`i32`, `i8`) admet donc `-1` (`enum E : i32 { Red = -1 }`). Seuls les
discriminants *implicites* partent de `0` et croissent.

Deux issues, non tranchées : soit la constante de cas que `drop_enum` construit
pour ce discriminant est bâtie en non-signé et **désynchronise le tag** sur un
enum à discriminant négatif — un miscompile réel, avec la fuite des champs
possédés de la variante que le commentaire nomme lui-même — soit elle est
correcte et c'est le commentaire, et l'hypothèse que trois lecteurs en tirent,
qui ment.

**À établir** : la constante de cas de `drop_enum` reproduit-elle le tag d'un
discriminant négatif (`enum E : i32 { Red = -1 }`, dont la variante possède un
champ) ? Puis aligner le commentaire de `stmt/drop_enum.rs:56-62` — qui affirme
`[0, 2^width)` là où `limits::fits` borne sur le backing signé — sur ce que le
code fait réellement.

**Garde** : un `compile_pass` marqué `ALLOC_BALANCED` sur un enum à discriminant
négatif dont la variante possède un champ.

## §242 — Une place `T[N]` reçoit encore un buffer hors de l'initialiseur

🟠 **Trois repros**, une seule cause. La forme `T[N](v)` bâtie *pour la place*
est corrigée (`ArrayRepeatSlot::Inline`) ; ce qui reste, ce sont les trois autres
portes par lesquelles une valeur rencontre une place `T[N]` — elles ne lui
passent pas le type de la place, ou l'assignabilité l'autorise à tort.

**(a) `return` d'un `T[N](v)`** — `hir_builder/stmt/return_stmt.rs` abaisse sa
valeur par `convert_expression`, sans `coerce::into_slot`, donc sans type de
destination :

```axle
fn make() : u8[128] {
    return u8[128](5);
}
```

→ `[E0001] Return type mismatch: expected u8[128], found i32*`. Le littéral
`[1, 2, 3]` de la même fonction compile et tourne.

**(b) un `T[]` affecté à un champ `T[N]`** — `init_extents_compatible` admet
`(Dynamic, Static)` parce qu'« either may become the local », ce qui est vrai
d'une **liaison** (`promote_array_size` réconcilie) et faux d'une **place** :

```axle
class C {
    pub m : u8[128];
    constructor() { self.m = u8[128](0); }
    pub fn rebind(mut self) : void { self.m = malloc<u8>(128); }
}
```

→ erreur interne de codegen, « store of a buffer pointer into an inline array
slot ».

**(c) le même `T[]` dans un littéral de struct** — même trou, autre porte, autre
chemin de codegen :

```axle
struct P { hi : u8[300]; }
fn main() : i32 {
    let buf : u8[] = malloc<u8>(300);
    let p = P { hi: buf };
    return 0;
}
```

→ « IR-assembly invariant violated: `store_at`: … the address holds
`[300 x i8]`, the value is `ptr` ».

**Cause** : la place est décidée à l'initialiseur (`SlotKind`), pas aux trois
autres portes. (a) n'a pas de `SlotKind` du tout ; (b) et (c) passent
l'assignabilité, dont la règle d'extension ne distingue pas une liaison d'une
place.

**Correctif à faire** : passer le type de la place à ces trois portes
(`lower_into_slot(…, SlotKind::Place)` au `return`, et une règle d'assignabilité
qui refuse `T[]` → `T[N]` là où la place n'est pas une liaison).

**Garde à poser avant de basculer** : `return i32[3](0)` dans une fonction
rendant `i32[]` — la place y donnerait un buffer *avec en-tête* là où le chemin
actuel rend un `HeapOwned` ; et l'affectation `let a : T[N] = <T[]>` sur une
liaison **re-liée**, dont l'élargissement est légitime et viendrait de
`promote_array_size`. Puis un `compile_fail` par porte.

## §243 — Un `u32` local passé à un `f64`, puis comparé, casse codegen

🟠 **Repro (5 lignes)** :

```axle
fn take(v : f64) : f64 { return v; }

fn main() : i32 {
    let u : u32 = 7;
    let x : f64 = take(u);
    if (x != 7.0) { return 1; }
    return 0;
}
```

→ `error[CODEGEN]: Internal codegen error: IntLiteral with non-integer HirType: F64`.
Un `IntLiteral` typé `f64` atteint `lower_int`
(`hir_codegen/expr/leaves/literals.rs`), qui n'accepte qu'un `int_kind()`.

**Ce qui a été écarté, et par quoi** (chaque piste a un repro qui la réfute) :

- **la signedness de la coercition** — c'est le défaut voisin, corrigé :
  `coerce_numeric` reçoit désormais le type source et choisit `sitofp` / `uitofp`.
  Un `u32` implicite en `f64` rend maintenant la bonne valeur ; ce repro-ci
  survit à ce correctif.
- **la substitution de `const_fold`** — `let mut u` (jamais écrit) échoue
  exactement pareil.
- **le littéral du `let`** — avec un **paramètre** `fn f(u : u32)` le même corps
  compile : il faut que `u` soit un **local** initialisé par un littéral.
- **`int_literal_with_target` / `const_int::lower`** — les deux refusent de
  reteinter un littéral quand la cible n'est pas entière (`is_integer()`).

**Reste à établir** : quelle passe construit ce `IntLiteral` en `F64`, et
pourquoi la combinaison « local + appel + comparaison » est nécessaire. Le
repro ci-dessus est minimal et stable.

**Garde** : le repro lui-même en `compile_pass`, plus le couple
`u32`/`u64` élargi implicitement en `f64` et relu
(`tests/samples/compile_pass/operators/unsigned_widens_into_float_exactly.axle`,
déjà en place).


## §246 — Un élément `Shared` donné en rvalue à `add` n'est jamais relâché

🟠 **Repro (aucune lecture)** :

```axle
class Guard {
    cell : i64;
    constructor(c : i64) { self.cell = c; }
    drop() { unsafe { let mut p : ptr<i32> = self.cell as ptr<i32>; *p = *p + 1; } }
}

fn main() : i32 {
    let mut cell : i64 = libc_malloc(4) as i64;   // le compteur
    { let mut xs : ArrayList<Shared<Guard>> = new ArrayList<Shared<Guard>>();
      xs.add(new shared Guard(cell)); }
    return *cell;                                  // 0 attendu = jamais relâché
}
```

**Le HIR le dit** — l'appelant, `main` :

```
let mut __ret5 : bool = ArrayList<Shared<Guard>>::method#5(local#2, shared Guard(local#0));
stack_dtor[class#17](local#2);
```

Le `shared Guard(…)` est passé **en ligne**, sans temporaire nommé, donc **sans
déc à la sortie de portée**. Et le callee, `add` :

```
refcount_inc(param#1);                            // la co-propriété du conteneur
reclaim_slot(self.field#0[self.field#1]) [refcount_dec];
self.field#0[self.field#1] = param#1;
```

Le paramètre est `Borrowed`, donc l'appelant ne le relâche pas non plus. Compte :
1 (la création) → 2 (l'inc) → le destructeur de la liste → 1 → **jamais 0, jamais
libéré**. L'élément ne tombe pas, et la fuite est invisible à toute lecture.

**Ce qui manque** : `own_arg_temps` (`hir_passes/memory/own_arg_temps.rs`) lie un
rvalue possédé à un temporaire pour lui donner son déc — il ne l'a pas fait ici.
Sa porte est le sujet : si elle exige un paramètre `Consumes` / `own`, un
paramètre de **co-propriété** (`Borrowed` chez l'appelant, inc chez le callee)
passe au travers, et l'acquisition que pose le conteneur n'a aucun propriétaire
en face. C'est la paire manquante de `insert_element_incs` : le côté
acquisition est écrit, le côté libération de l'argument rvalue ne l'est pas.

**Garde à poser** : un sample `EXPECTED_EXIT` à compteur de `drop()` — le même
programme, exigeant que le compteur lise le nombre d'éléments ajoutés. Rouge
aujourd'hui (il lit 0).
