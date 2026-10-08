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

### 151. Un `impl Self` sur un trait à plusieurs méthodes est jeté sans un mot 🟠

La table `impl Self` est plate : `ImplSelfBranch { pattern, body, span }` — une
branche est `Type => corps` et **ne nomme aucune méthode**. Le compilateur résout
l'ambiguïté en refusant d'en avoir une : `preregister_ids`, `trait_def` et
`lower_decls` testent tous les trois `methods.len() != 1` et rendent la main.

Pour un trait à plusieurs méthodes il ne reste donc **rien** : aucun emplacement
réservé (la passe 1 rend avant d'en poser), aucun corps abaissé ni vérifié, aucune
ligne dans `impl_self_methods`, aucune entrée dans `trait_impl_self`. La
conformance tombe avec la table : le site de borne rend `E0601`, un appel direct
`prim.m()` rend `E0015` par `method.rs`, et l'offre de boxage valeur→trait
disparaît (`has_impl_self` lit la table vide). **Aucun de ces diagnostics ne
mentionne la table ignorée** : le lecteur voit une erreur sur son appel, jamais la
déclaration qu'il a écrite et que personne n'a lue.

**Repro** : un trait à deux méthodes portant un `impl Self { i32 => 1 }`, et un
appel `1.m()`. Attendu : un diagnostic à la déclaration. Constaté : `E0015`
« method not found », qui envoie le lecteur chercher le défaut dans son appel.

**Ce qui le fermerait** : un diagnostic typé à la déclaration
(`lower_decls::on_trait`, quand `impl_self` est non vide et `methods.len() != 1`),
nommant le trait et le nombre de méthodes. La table par méthode n'est pas un
correctif à cette échelle : `ImplSelfBranch` n'a pas de dimension de méthode, donc
la nommer est un changement de **grammaire**, et les six lecteurs keyés sur
`(trait, receiver)` devraient grandir d'un coup — `trait_box/synth.rs`
`resolve_body` ignore `name` entièrement et boxerait le même corps pour chaque
méthode.

**Garde** : un test unitaire dans
`crates/2-sema/axle_sema/src/tests/core/declarations.rs` — `analyze` une source à
deux méthodes et asserter le nouveau code. Un `compile_fail` ne peut pas le
porter : le programme échoue déjà, avec le mauvais diagnostic, donc le sample
serait vert sans le correctif.

### 154. Un local dont la réassignation change de palier n'est ni réclamé ni détruit 🟠

```axle
fn worker(tag : i64, ctr : Shared<Counter>) : i64 {
    let prev : Tracker = new Tracker(tag, ctr);   // pile
    let i : i64 = 1;
    while (i <= 3) {
        prev = new Tracker(tag + i, ctr);         // arène
        i = i + 1;
    }
    return prev.id;
}
```

Le local est déclaré par une valeur allouée sur la **pile**, puis réassigné trois
fois par des valeurs allouées dans l'**arène**. Le palier de la déclaration est
celui que `mk_dec_stmt` relit pour construire la libération, et aucun reclaim
n'est émis sur les trois stores : la valeur de la déclaration n'est donc ni
libérée à l'écrasement, ni détruite à la sortie de portée. Son `drop()` ne court
jamais, et le `Shared<T>` qu'elle retient garde son incrément — le compteur
qu'elle partage ne redescend plus à zéro.

Le corps de la boucle n'a pas de `StackDtor` non plus : la libération de portée
est « abandonnée », l'issue que la doctrine de `drop_insertion` nomme déjà quand
aucun nom ne reprend le backing.

**Repro, et il est mesuré par le corpus lui-même** :
`tests/samples/compile_pass/concurrency/arena_across_suspend.axle` construit
quatre `Tracker` par worker — la déclaration et trois réassignations — donc huit,
et asserte `ctr.hits == 6`. Le sample est vert : six destructeurs sur huit
constructions.

```bash
cargo run -p axle_cli -- build \
  tests/samples/compile_pass/concurrency/arena_across_suspend.axle --emit=hir
# worker : `let prev : Tracker* = stack Tracker(…)` puis, dans la boucle,
# `local#0 = arena Tracker(…)` — et aucun statement de reclaim dans le corps.

cargo run -p axle_cli -- build \
  tests/samples/compile_pass/concurrency/arena_across_suspend.axle --emit=llvm
# `Tracker::__dtor` n'apparaît qu'à sa définition et dans les trois
# `axle_arena_push_finalizer` de la boucle : aucun appel direct, donc les deux
# valeurs de déclaration ne sont jamais détruites.
```

**Ce qui est ouvert n'est pas la fuite, c'est lequel des deux ment.** L'éligibilité
du reclaim local est un plancher flow-insensible — type possédé, initialiseur
fraîchement alloué, réassigné, jamais aliéné, chaque valeur assignée une
allocation fraîche — et ce local satisfait les cinq. Le seul test de palier que
le scan fasse est `is_huge_tier_alloc`, qui disqualifie *tout le local* quand une
valeur franchit la frontière mmap : la raison donnée est exactement la nôtre —
`mk_dec_stmt` reprend le plan de la **déclaration**, donc un store qui franchit
un palier serait libéré par le mauvais allocateur partout où le reclaim
tirerait. Un franchissement pile ↔ arène a la même forme, et rien ne le refuse.

**Pour le fermer** : décider où le plan doit être lu. Émettre le reclaim avec le
plan de *la valeur écrasée* plutôt qu'avec celui de la déclaration ferme le fond
du problème — c'est ce qui rend un franchissement de palier sûr, et ce qui
permettrait alors d'élargir `wrong_tier_def` au-delà du seul palier mmap au lieu
de le laisser être le seul garde. L'alternative — tester l'égalité de plan par
site et laisser la valeur à un cleanup de portée quand le site franchit — ferme
la fuite en renonçant au reclaim sur ces sites.

**Garde** : le compteur du sample
`tests/samples/compile_pass/concurrency/arena_across_suspend.axle`, dont la ligne
`if (ctr.hits != 6) { return 4; }` est à porter à `!= 8` — huit constructions,
huit destructeurs — puisqu'il mesure déjà exactement cette propriété : il est
vert à six, son commentaire nomme les deux valeurs de déclaration perdues, et le
correctif le fait passer au rouge (code 4) tant que la ligne n'est pas basculée. Le second garde est un test de sema qui asserte la
présence du statement de reclaim sur un local déclaré pile et réassigné arène :
le compteur seul ne dit pas *quel* palier a été libéré.

---

### 169. Le porteur 0 né d'un `Thread::run` perd, à sa sortie, les tâches empruntées qu'il tient parquées 🟠

Quand le premier `spawn` d'un programme est fait dans un corps de
`Thread::run`, c'est ce fil qui boote le pool et devient le porteur 0. À la fin
du corps, `thread_teardown::run` retire sa ligne (`carrier_registry::retire`)
puis appelle `thread::teardown`, qui détruit sa table de tâches — y compris les
tâches **empruntées** à un autre propriétaire et parquées là. Le propriétaire
garde une ligne `OnLoan` que plus rien ne réglera : son `await` ne rend jamais
la main. `thread_teardown::run` jette déjà les résultats en file vers ce fil
(`loan::discard_unsettled`), `inbox_of` refuse une ligne retirée et
`lend_target` ne prête plus depuis elle ; ce qui reste est la tâche **déjà
courue**, qui ne peut pas migrer.

**Repro** (non exécuté, trouvaille de lecture) : `main` lance
`Thread::run(boot)` ; `boot` fait le premier `spawn` du programme, puis rend
la main ; une tâche que le porteur de `boot` a empruntée se parque sur un canal
que `main` alimente ensuite ; l'`await` de son propriétaire ne revient pas.

**Ce qui bloque** : une décision de conception — le porteur sortant sert ses
tâches empruntées jusqu'à leur fin avant `thread::teardown`, ou poste à chaque
propriétaire un `Completed` portant une exception (« carrier exited »), ou le
porteur 0 n'emprunte jamais. Un bloc qui a tourné ne se re-loge pas ailleurs.

**Garde** : un test de `carrier/tests.rs` avec un pool booté depuis un fil de
`Thread::run`, la tâche empruntée parquée au moment où le corps rend ; il faut
pour cela un pool démarrable par test, que le harnais actuel (un pool par
processus de test) n'offre pas.

---

### 170. Une primitive relâchée pendant qu'une tâche l'attend la laisse parquée pour toujours 🟠

`CountDownLatch`, `ReentrantLock`, `ReadWriteLock` et `Semaphore` s'enregistrent
en `Arc<T>` (`native/handles.rs::shared_or_raise`) : une tâche parquée attend
sur sa propre part, donc le `__release` du propriétaire ne libère plus la
mémoire sous elle. Mais rien ne la **réveille** : la primitive n'a pas de
fermeture, et l'attente reste inscrite sur une liste que plus personne ne
libérera. Un canal, lui, se ferme et réveille ses attentes
(`InterruptedException`).

**Repro** (non exécuté) : une fonction crée `new CountDownLatch(1)`, `spawn`
une tâche qui y fait `waitFor()`, et rend sans `countDown()` ; `main` fait
`await` sur la tâche → blocage.

**Ce qui bloque** : un `close()` sur les primitives d'attente du runtime
(`concurrency/wait/{latch,lock,rwlock,semaphore}.rs`) qui marque la primitive
fermée, réveille toute la liste et fait répondre l'attente `Err(Closed)` ;
puis `latch.rs` / `locks.rs` ferment la primitive dans `__release` avant de
lâcher leur part, comme `channels.rs`.

**Garde** : le repro en sample, l'attente sous `.timeout(…)`, attendu :
`InterruptedException` dans la tâche avant l'échéance.

---

### 172. `Process.waitFor` parqué : `destroy()` ne fait rien, et un second `waitFor` rend `-1` 🟡

`waitFor` sort l'enfant de l'état du processus sous le verrou et l'attend sur un
ouvrier d'offload (`native/sys/subprocess.rs`, `Waiting::OnWorker`) : le verrou
n'est plus tenu pendant l'attente, mais l'enfant non plus. Un `destroy()` d'une
tâche sœur pendant ce temps ne trouve rien à tuer — l'attente dure autant que
l'enfant — et un second `waitFor` concurrent répond `-1` au lieu d'attendre le
premier.

**Repro** : `waitFor()` dans une tâche sur un enfant `sleep 30`, `destroy()`
depuis `main` 100 ms plus tard ; `waitFor` ne revient qu'au bout des 30 s.

**Ce qui le fermerait** : scinder l'enfant en une poignée de mise à mort
partagée avec l'ouvrier qui attend, et faire attendre un second `waitFor` sur
le résultat du premier.

**Garde** : le repro, `waitFor` borné par un `.timeout(…)` sur sa tâche,
attendu : la réponse avant l'échéance.

---

### 173. E0767 ne voit pas un destructeur ni un `close()` inséré par le compilateur 🟠

```axle
use std::concurrent::ReentrantLock;

class Guard {
    l : ReentrantLock;
    constructor(l : ReentrantLock) { self.l = l; }
    fn drop(self) : void { self.l.lock(); }
}

async fn f(l : ReentrantLock) : i32 {
    let g : Guard = new Guard(l);
    await Async::sleep(1);
    return 0;
}
```

Compile sans E0767, et le destructeur parque la pile de la machine à la sortie
de portée. `async_check` et `suspending::derive` tournent **avant**
`drop_insertion` : le graphe (`EdgeScan`) ne classe que les arêtes d'appel et
d'allocation, donc il est aveugle aux appels de destructeur et de `close()`
pour toute trame, pas seulement les corps `async`.

**Ce qui bloque** : soit un fait « le destructeur de cette classe peut se
parquer » par classe, dérivé du `FunctionId` du destructeur via
`SuspendingFrames::verdict` et lu pour chaque local possédé de type classe d'un
`async fn` (une sur-approximation, la propriété étant décidée plus tard), soit
le contrôle déplacé après `drop_insertion`. C'est un choix d'ordonnancement des
passes.

**Garde** : ce repro en `compile_fail`, `EXPECT_ERROR: E0767`. *Repro non
exécuté.*

---

### 174. Le résultat d'une entrée de `Thread` que `of_value` ne sait pas libérer fuit 🟡

Le thunk d'un `Thread::run` / `Thread::create` libère la valeur de l'entrée
selon `HirSpawn::result` (`SpawnResult::Discarded`) : `string`, objet possédé
nu, `Shared<T>`. `AsyncDropKind::of_value` répond `None` pour tout le reste —
une struct ou un tuple à champs possédés, un `T[]`, une classe handle du stdlib
(qui veut `close` puis `__release`, pas `free`) — et le thunk ne libère alors
rien.

Fuit aussi, par choix, une forme libérable dont l'entrée ne prouve pas qu'elle
cède la propriété : `hir_analyses::thread_result_release` ne stampe
`Discarded(Some)` que sur `returns_fresh_alloc` / `returns_owned_string` /
`Shared`, et laisse `None` à un retour d'alias, un paramètre `own` rendu, une
entrée par slot de trait ou valeur de fonction, une entrée `async fn`. Un fait
« ce retour cède la propriété » plus fin que `returns_fresh_alloc` (qui
couvrirait le paramètre `own` rendu) fermerait ce volet.

**Repro** : `fn mk() : i32[] { return [1, 2, 3]; }` puis
`Thread::run(mk).join();` dans une boucle : le tampon fuit à chaque tour.

**Ce qui bloque** : aucune forme de libération runtime / ABI pour ces formes
depuis le thunk ; la teardown d'un `T[]` est la marche par slot que
`lower_free_array` émet, pas un appel.

**Garde** : un cas `alloc_balanced` de l'intégration sur le repro.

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

### 178. Un handle de tâche abandonné sans `await` laisse son résultat et ses arguments prêtés au frame 🟡

Le résultat d'une tâche que personne ne consomme est relâché quand l'abandon
est un `.timeout(ms)` expiré. Un handle **jamais attendu** — sortie anticipée,
`throw` entre le `spawn` et l'`await`, ou handle qui meurt avec son frame —
n'a pas d'abandon : le résultat possédé (`string`, objet, `T[]`) fuit, et
l'argument que la tâche empruntait (`Lent`) est relâché par le frame à la sortie
de portée pendant que la tâche peut encore le lire.

**Repro** (non exécuté) : `let h : Future<string> = spawn slow(label);` suivi
d'un `return` avant tout `await h`, `slow` attendant sur un canal ; `--alloc-stats`
montre le `string` jamais libéré, et `label` est libéré sous la tâche.

**Ce qui bloque** : décider entre refuser (E0769 étendu à « handle non consommé
sur un chemin de sortie ») et lier la vie de l'argument au handle, qui doit alors
joindre ou abandonner à sa mort. `.claude/docs/errors/codes/concurrency.md` dit
aujourd'hui « Not refused: a handle dropped unawaited ».

**Garde** : le repro en `compile_pass` marqué `ALLOC_BALANCED`, ou en
`compile_fail` si le refus est choisi.

---

### 218. La reprise d'un `await all` est construite avec l'état d'émission du frame appelant 🟠

`build_join_resume` (`hir_codegen/concurrency/join_resume.rs`) ouvre un `SynthFn`
sans échanger `cg.state`, là où `build_thunk` fait un `mem::take`.
`unbox_composite_result` passe désormais par `RuntimeCall`, dont la porte
synchronise le curseur d'arène (`alloc/arena_inline.rs`) à partir des allocas du
frame englobant : elle émet un `load`/`store` sur une alloca d'une autre fonction.

**Repro** (non exécuté) : un `main` qui marque l'arène (`new Pair(1, 2)` routé en
arène) et contient `await all` sur des `async fn … : i32[]` ; `module.verify()`
répond « Referring to an instruction in another function ».

**Ce qui bloque** : rien — reprendre le `mem::take` de `build_thunk`, idéalement
dans un helper « émettre sous un état neuf » que les deux partagent.

**Garde** : le repro en `compile_pass`, plus un test codegen qui pose un
`arena_cursor_slot` avant de lowerer un `JoinCreate` à élément en boîte puis vérifie.

---

### 219. Un alias `Shared` net-zéro dont la projection est retournée lit l'objet après sa libération 🟠

```axle
class Leaf { pub(file) v : i64; constructor(v : i64) { self.v = v; } }
class Node { pub(file) child : Shared<Leaf>; constructor(c : Shared<Leaf>) { self.child = c; } }
fn pick() : Shared<Leaf> {
    let cur : Shared<Node> = new shared Node(new shared Leaf(7));
    let alias : Shared<Node> = cur;
    return alias.child;
}
```

`covered_aliases` (`axle_hir_facts/ownership/rc.rs`) accepte l'alias lu une seule
fois comme receveur de projection ; `drop_insertion` n'enregistre aucune release
pour lui et `release_is_a_count` ne note pas `alias → cur` dans `borrow_aliases`.
`reads_freeable_owning_binding` répond donc faux : le `RefcountDec` de `cur` est
émis **avant** `alias.child`. Même trou pour une queue de bloc (`kept_alive_by`).

**Ce qui bloque** : traiter un local net-zéro lu en position de sortie comme une
lecture de sa source (hoist de la valeur avant le dec), ou refuser l'alias à
`covered_aliases` dans ce cas.

**Garde** : un sample `compile_pass/memory` du repro, plus un test HIR qui affirme
que le `return` lit un temporaire déclaré avant le `RefcountDec` de `cur`.

---

### 220. `spawn` ne retient pas un paramètre emprunté : l'argument est libéré, ou son `synchronized` éludé, sous une tâche vivante 🟠

`store_away` traite un `Spawn` comme un appel ordinaire, donc un paramètre
emprunté passé à `spawn` n'est pas « retenu » : chez l'appelant l'objet reste
`Confined`, est promu en pile ou libéré à la sortie du frame, et
`monitor_exclusion` (qui fait confiance à `Confined`) déclare `Vacuous` le
`synchronized` d'un objet que la tâche verrouille aussi. E0769 ne collecte que
les `RootBinding::Local`, jamais un `Param`.

**Repro** (non exécuté) :

```axle
fn start(h : Holder) : Future<Node> { return spawn child(h); }
fn outer() : Future<Node> { let h = makeHolder(1); return start(h); }
```

`h` est libéré (ou dépilé) pendant que la tâche lit `h.n` ; et un `Counter`
verrouillé par `synchronized` dans `main` et dans `bump(c)` lancé via
`launch(c) { return spawn bump(c); }` perd son exclusion mutuelle.

**Ce qui bloque** : `store_away` doit marquer `Keep::Retained` chaque paramètre à
la racine des arguments d'un `Spawn` (fuite plutôt que use-after-free), ou E0769
doit couvrir `Param`. La page `memory/tiers/shared-refcount.md` dit déjà qu'un
passage à `spawn` capture le paramètre : c'est vrai de la marche de capture, pas
de l'analyse d'échappement.

**Garde** : un test `store_away` « spawn d'un paramètre ⇒ `retains()` » et le repro
`synchronized` en compile-and-run, plus un test HIR `exclusion == Observable`.

---

### 221. Une sortie de batch par un `defer` perd le test de dernière libération d'une release qui le précède 🟡

`mark_release_order` calcule la marque `RuledOut` sur tout le batch, mais
`push_entry` s'arrête au premier `Defer` qui sort (`return`, `throw`). Une
release placée avant ce `defer`, marquée `RuledOut` parce qu'un co-propriétaire la
suit dans le batch, perd son test alors que ce co-propriétaire ne sera jamais
émis : fuite, pas de double free.

**Ce qui bloque** : tronquer `entries` au premier `Defer` sortant avant
`mark_release_order`. **Garde** : un test `release_order` avec un `defer` qui
retourne au milieu d'un batch de deux co-propriétaires.

---

### 222. `branch_outline` lit trois faits avant que leurs analyses aient tourné 🟡

`hir_passes/branch_outline/pass.rs` lit `uses_arena`, `may_throw` et
`is_template_body` (et `region.rs` lit `callee.may_throw`), mais
`run_post_check` — qui contient la passe — précède `run_analyses` dans
`pipeline/orchestrate.rs`, seul écrivain de ces trois champs. `uses_arena` et
`is_template_body` valent toujours `false` à ce moment, et `may_throw` n'est
rempli qu'incidemment par l'instantané de `licm` : avec `licm` désactivé, un
appelé qui lève est lu comme sûr, et un corps de template générique peut être
découpé.

**Ce qui bloque** : déplacer la passe après les analyses, lui faire calculer ses
faits comme `licm`, ou lui déclarer un `requires` inter-phase. **Garde** : un test
avec `licm` désactivé et un appelé qui lève, et un template générique.

---

### 223. Un corps de lambda n'a ni stamp de handover ni E0769 🟡

`handover/mod.rs` laisse un corps de lambda non tamponné, ce qui se lit « tout est
prêté », et `async_check` ne parcourt que `iter_user_functions`. Un `spawn` accepté
dans une lambda dont le handle sort du frame libère l'argument prêté sous une
tâche vivante.

**Repro** (non exécuté) : une lambda qui fait `return spawn child(x)` sur une capture.
**Ce qui bloque** : tamponner aussi `program.lambdas` et y lancer E0769, ou refuser
`spawn` dans une lambda. **Garde** : un `compile_fail` du repro.

---

### 224. Les résultats d'une tâche abandonnée en attente de libération sont perdus à la fin du fil 🟡

`TaskTable::released_later` (`task/table.rs`) garde des `AbandonedOutcome` que
`wake_parked_tasks` libère ; si le fil se termine avant, `thread::teardown()`
détruit le `Vec` sans `Drop` : le résultat possédé et l'exception capturée fuient.
Voisin de §169.

**Ce qui bloque** : vider `take_released_later()` et appeler `release()` avant le
`clear` dans `thread::teardown`. **Garde** : un test qui pose un `AbandonedOutcome`
à `ResultDrop::Owned(Some(compteur))`, lance le teardown et vérifie `compteur == 1`.

---

### 196. Sur Windows, une écriture bloquante peut encore dormir dans le noyau au milieu d'un morceau 🟡

`BlockingWait::send_all` (`native/net/sys/blocking_wait.rs`) attend que le
descripteur soit inscriptible avant chaque `send`, mais sur un descripteur en
mode bloquant l'inscriptibilité ne garantit pas que **tout** le morceau tienne
dans le tampon d'envoi : le `send` peut se bloquer dans le noyau sur le reste.
Le `shutdown` de Winsock ne réveille pas un appel déjà bloqué, donc un `close()`
d'une tâche sœur n'y arrive pas ; l'écriture ne finit qu'à `SO_SNDTIMEO` ou quand
le pair vide son tampon. Sur unix le `shutdown` réveille l'appel.

**Repro** (non exécuté) : sur Windows, un pair qui ne lit jamais ; l'écrivain
envoie quelques Mio par `SocketOutputStream.writeFrom` sans délai ; une tâche
sœur appelle `close()` ; l'écriture ne rend pas la main.

**Ce qui bloque** : un `send` non bloquant **par appel** dans le seam — passer
le descripteur en non bloquant pour les écritures de flux (c'est déjà l'état
que `Sock::nonblocking` suit), ou borner chaque morceau à la place libre que le
socket rapporte. Même prérequis que §183.

**Garde** : le jumeau côté écriture de
`test_input_stream_read_into_releases_the_socket_lock_while_parked`
(`native/net/stream.rs`) : un pair muet, un `writeFrom` assez gros pour remplir
le tampon, un `close()` qui doit finir l'écriture en erreur en moins d'une
tranche.

---

### 197. Une tâche démontée en pleine attente bloquante laisse une fenêtre de réutilisation du descripteur 🟡

Le worker d'une lecture ou d'une écriture bloquante tient le numéro brut du
descripteur, pas le `Sock`. Quand la dernière part du `Sock` tombe sous lui — sa
tâche démontée pendant l'attente — `Drop` lève d'abord la marque de fermeture,
et le worker s'arrête à sa prochaine vérification. Reste la fenêtre entre cette
dernière vérification et le `recv` / `send` : le descripteur a pu être fermé et
son numéro rendu à une ouverture concurrente, et le worker lit ou écrit alors
un autre socket.

**Repro** : non déterministe — une tâche démontée pendant un `readInto` parqué,
une ouverture de socket concurrente qui reçoit le même numéro dans la fenêtre.

**Ce qui bloque** : une part non possédante que le worker tienne et qui diffère
le `sys::close` (pas la libération du réacteur, qui appartient au fil qui la
fait) jusqu'au retour du worker.

**Garde** : un test unitaire qui laisse tomber la dernière part du `Sock`
pendant qu'un `BlockingWait` attend et vérifie qu'il rend `Ok(0)` sans avoir
appelé `recv` sur un numéro fermé.

---

### 198. Sur Windows, `SocketInputStream.close()` ne lève pas la marque de fermeture 🟢

`SocketInputStream.close()` ne ferme que la direction lecture
(`shutdown(Read)`) et ne lève pas la marque que lit le worker d'une lecture
bloquante. Une lecture parquée ne finit alors qu'avec des données, à l'échéance,
ou par `WSAESHUTDOWN` si `select` rapporte le socket lisible — pas de façon sûre
par la fin de flux (`0`) que `Socket.close()` garantit.

**Repro** (non exécuté) : sur Windows, `readInto` parqué sur un pair muet, puis
`close()` du `SocketInputStream` depuis une autre tâche ; la lecture ne rend pas
`0` dans la tranche.

**Ce qui bloque** : décider si fermer le flux d'entrée doit finir une lecture en
cours comme le fait la fermeture du socket — la marque est aujourd'hui celle du
socket entier, et une écriture ne doit pas la voir.

**Garde** : le repro en test de `native/net/stream.rs`, attendu `Ok(0)` en moins
de deux tranches.

---

### 202. Un porteur pair dont le chemin de faute est refusé avant la publication du registre perd son retrait 🟢

Les pairs sont créés pendant que `Registry::build` tourne, avant que le registre
soit publié. Un pair dont `carrier::arm_once` échoue appelle
`carrier_registry::retire` tout de suite ; si la construction n'a pas encore
publié la table, `with_own_row` lit `started()` à `None` et le retrait ne
s'écrit nulle part. La ligne reste `Starting`, que la règle de déférence compte
comme en attente : un porteur chargé peut lui laisser une tâche, réveillée sur
une boîte que personne ne vide — jusqu'à ce que le propriétaire la reprenne après
`RECLAIM_AFTER`. Un coût de latence par tâche publiée, pas une tâche perdue.

**Repro** (non exécuté, trouvaille de lecture) : une plateforme qui refuse
`sigaltstack` / le gestionnaire vectoriel à un pair, et un pair qui démarre
avant la fin de la boucle de création des autres.

**Ce qui bloque** : choisir où attendre la publication — `serve` qui attend
`started()` avant de se retirer (borné par la fin du build, qui ne fait que
créer des fils), ou `build` qui crée les lignes `Retired` d'emblée pour un pair
signalant son échec par un canal de démarrage.

**Garde** : un test de `carrier/registry.rs` qui appelle `retire` depuis un fil
lié à une ligne d'un registre non publié, puis publie, et attend la ligne
`Retired`.

---

### 214. Un `Future<T>` d'un appel direct à `async fn` qui s'échappe n'est pas refusé : l'argument qu'il aliase fuit 🟢

```axle
class Holder { pub(file) n : Node; constructor(own n : Node) { self.n = n; } }
async fn aliasing(h : Holder) : Node { await Async::sleep(1); return h.n; }
fn escape(ctr : Shared<Counter>) : Future<Node> {
    let h : Holder = makeHolder(4, ctr);
    return aliasing(h);
}
```

Le frame de la coroutine stocke le pointeur de `h` ; `escape` rend le `Future`,
donc `h` meurt à son retour alors que la coroutine lit encore `h.n`. La bonne
réponse est de refuser le programme — la faute que E0769 attrape pour un
`spawn` (`task_borrowing_a_freed_local_returned_is_e0769.axle`) — mais
`LentLaunches::of_future_call` ne collecte aucune origine pour un appel direct,
si bien que le handle qui s'échappe n'est pas vu. En attendant, `collect_exit_
escaping_locals` retient la libération de `h` (le résultat de l'appel peut
nommer un opérande) et le frame ne dépose rien pour un argument que le résultat
peut aliaser : le programme compile, laisse fuir `h` — jamais un pointeur
dangling, jamais une double libération.

**Pour le fermer** : donner une origine à `of_future_call` (les arguments d'un
appel direct, lus depuis le résultat de l'appel) pour que `leaving` refuse le
handle. **Garde** : ce repro en `compile_fail`.

### 215. Un fil hors du pool dont une tâche attend une primitive parque sur le tic de sondage, donc un réveil croisé arrive jusqu'à 50 ms en retard

Un `Thread::run` qui a repris une tâche (`take_back`) et la parque sur un
`WaitList` n'est compté par aucun `has_outstanding` de sa boîte : `idle_park`
choisit la porte `PollTick` et dort `MAX_PARK` (50 ms) si une minuterie est
posée. Le réveil posté dans sa boîte (`wake_task_homed`) ne perd rien — il est
appliqué à la boucle suivante — mais il notifie une condvar sur laquelle
personne n'attend, d'où `wait_by_polling` (`wait/drive.rs`) que `thread/finish.rs`
garde pour un handle sans propriétaire.

**Pour le fermer** : compter dans la boîte du fil les tâches que `park_waiting`
y range, comme `frame_waiting` compte les trames, pour que `inbox_work` choisisse
la porte `Inbox` ; `wait_by_polling` et `TIMED_WAIT_SLICE` n'ont alors plus
d'appelant. **Garde** : une tâche d'un fil `Thread::run` parquée sur un canal,
réveillée depuis un porteur avec une minuterie lointaine posée, qui reprend en
bien moins que `MAX_PARK`.

---
