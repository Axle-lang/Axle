# Axle — Concurrence : spécification complète

> **Statut vérifié le 14 septembre 2026 : rien n'est construit.** L'arbre porte
> encore les deux mondes que cette spec fusionne — `HirType::Future`
> (`crates/0-base/axle_hir/src/ty/mod.rs`), le mot-clé `async`
> (`crates/1-frontend/axle_lexer/src/keywords.rs`), et les codes que le §11
> supprime sont tous `live` au catalogue
> ([`.claude/docs/errors/catalogue.md`](../../../docs/errors/catalogue.md) :
> E0719, E0721, E0723). Côté stdlib, `concurrent.axle` ne déclare ni `TaskGroup`
> ni `Chan<T>` ni `Sender<T>`.
>
> Les §1 à §13 sont des **décisions arrêtées** — elles sont recensées au registre
> [`../../decisions/README.md`](../../decisions/README.md) ; le §18 est ce qui
> reste à trancher. Le §16 nomme les deux fonctionnalités langage sans lesquelles
> rien de tout ceci ne s'écrit.

Document de référence. Il remplace tout ce qui précède sur le sujet.
Public : l'implémentation du compilateur et du runtime, la rédaction de la
documentation, et la relecture de code.

**Principe directeur unique :**

> Une seule façon de faire une chose. Quand il y en a deux, l'une des deux est un
> détail d'implémentation qui a fui dans la surface publique.

---

# Table des matières

1. [Décisions arrêtées](#1-décisions-arrêtées)
2. [Le modèle d'exécution](#2-le-modèle-dexécution)
3. [Vocabulaire](#3-vocabulaire)
4. [`spawn`](#4-spawn)
5. [`Task<T>`](#5-taskt)
6. [`TaskGroup`](#6-taskgroup)
7. [`Chan<T>` et `Sender<T>`](#7-chant-et-sendert)
8. [Synchronisation](#8-synchronisation)
9. [Threads OS bruts](#9-threads-os-bruts)
10. [Les quatre règles](#10-les-quatre-règles)
11. [Codes d'erreur](#11-codes-derreur)
12. [Recettes](#12-recettes)
13. [Anti-patterns](#13-anti-patterns)
14. [Migration depuis 0.13.2](#14-migration-depuis-0132)
15. [Notes d'implémentation](#15-notes-dimplémentation)
16. [Dépendances langage](#16-dépendances-langage)
17. [Liste de contrôle](#17-liste-de-contrôle)
18. [Questions ouvertes](#18-questions-ouvertes)

---

# 1. Décisions arrêtées

| Sujet | Décision |
|---|---|
| Modèle | **Tâches avec pile** (stackful). 4 Ko initiaux, extensibles. |
| Verbe de lancement | **`spawn`** — conservé, sémantique élargie. Pas `go`, pas `start`. |
| Type de poignée | **`Task<T>`** — un seul. `Future<T>` supprimé. |
| Verbe de consommation | **`await`** — un seul. `.join()` supprimé. |
| Couleur de fonction | **Aucune.** `async fn` supprimé. L'effet « peut suspendre » est inféré. |
| Délai | **`.within(ms)`** — un seul. Rend un `Task<T>`, n'attend pas. |
| Propriété | Un `Task<T>` est une **ressource** : E0511 s'applique. Aucune jointure implicite. |
| Groupes | **`TaskGroup`**, `Closeable`, `await group`. |
| Canaux | **`Chan<T>` / `Sender<T>`**, génériques. Fermeture par **comptage des senders**. |
| Multiplexage | **Pas de `select`.** `Task::any([a.recv(), b.recv()])`, garanti par le runtime. |
| Verrous | **`synchronized (a, b)`** conservé. Forme sans clé **supprimée**. |
| Annulation | **Coopérative**, observée aux points de suspension. |
| Threads OS | **`std::sys::Thread`** — API de bibliothèque, explicite, rare. Aucun alias syntaxique. |
| Mots-clés gagnés | **Zéro.** |

**Rupture assumée :** `spawn f(x)` garantissait un thread OS dédié ; il garantit
désormais qu'une tâche qui bloque ne gèle personne. Le code existant continue de
fonctionner ; ce qui change est le coût, pas le comportement observable. À écrire
dans les notes de version.

---

# 2. Le modèle d'exécution

## 2.1 Schéma

```
  TÂCHES (des milliers ; 4 Ko de pile chacune)
  T1  T2  T3  T4  T5 … T5000
   │   │   │   │   │
   └───┴───┬───┴───┘
           │  file d'exécution
   ┌───────┴────────┐
   │  ORDONNANCEUR  │
   └──┬──┬──┬──┬────┘
      │  │  │  │        PORTEURS (threads OS ; ~N cœurs ;
     P1 P2 P3 P4 …       créés au démarrage, jamais par tâche)
      │  │  │  │
  ────┴──┴──┴──┴────    cœurs physiques
```

Une tâche est en file ; un porteur la prend, l'exécute jusqu'à suspension ou fin,
puis en prend une autre.

**Le nombre de threads OS ne dépend pas du nombre de tâches.**

## 2.2 Les trois cas, et pourquoi ils suffisent

**Cas A — la tâche attend le noyau.**
`sock.read(1024)` appelle `read()` non bloquant, reçoit `EWOULDBLOCK`, inscrit le
fd au réacteur (epoll / kqueue / IOCP), sauvegarde le pointeur de pile, rend le
porteur en ~2 µs. Quand le noyau signale le fd, l'ordonnanceur remet la tâche en
file et un porteur reprend à l'instruction suivante.

→ C'est ce que faisait l'ancien « monde async ». Même réacteur, même coût, même
passage à l'échelle.

**Cas B — la tâche calcule.**
`scanHtml(body)` ne suspend jamais et garde son porteur 40 ms. Les autres
porteurs font autre chose. Quatre scans lancés ensemble occupent quatre cœurs.

→ C'est ce que faisait l'ancien « monde thread ». Parallélisme réel, sans
`pthread_create`.

**Cas C — la tâche bloque dans du FFI opaque.**
`getaddrinfo()` part dans la libc et ne rend rien pendant 200 ms. Le porteur est
réellement perdu. Un **superviseur** détecte qu'un porteur n'a pas rendu la main
depuis le seuil (§15.4) alors qu'il est dans un appel externe, et fabrique un
porteur de remplacement. La tâche récupère le sien au retour ; le surnuméraire
est recyclé.

→ **Le cas C est la seule raison d'être de l'ancien schisme.** Une coroutine sans
pile n'a pas de pile à garder, donc on ne peut pas la sortir de son porteur au
milieu d'un appel ; donc bloquer était interdit ; donc il fallait un second monde
où c'était permis ; donc un second type, un second verbe, une seconde API de
délai. Avec une pile, le cas C se traite au runtime et le schisme disparaît.

## 2.3 Les points de suspension

Liste exhaustive. Toute autre opération ne suspend pas.

| Opération | Suspend |
|---|---|
| `await t` | oui |
| `ch.recv()` sur canal vide | oui |
| `s.send(v)` sur canal plein | oui |
| `for (x of ch)` en attente | oui |
| `Clock::sleep(ms)` | oui |
| toute I/O du runtime (socket, fichier, DNS, HTTP) | oui |
| `synchronized (x)` en attente du verrou | oui |
| `sem.acquire()`, `latch.wait()` | oui |
| `th.join()` sur un `Thread` OS | oui |
| `ch.tryRecv()`, `s.trySend()`, `sem.tryAcquire()` | non |
| `t.isDone()`, `t.cancel()` (la demande) | non |
| un appel `extern "C"` | non (cas C) |

## 2.4 Ce que le développeur doit savoir

Rien de la §2.1 à la §2.2. Il écrit du code séquentiel ; une I/O est un appel qui
peut prendre du temps. Il ne choisit pas le porteur, ne compte pas les threads,
ne sait pas si sa tâche est sur la boucle ou sur un cœur.

Il n'a besoin de le savoir que dans quatre cas, tous couverts par les règles de
la §10 et vérifiés à la compilation ou documentés.

---

# 3. Vocabulaire

Trois mots. Chacun désigne exactement une chose.

| Mot | Définition |
|---|---|
| **Tâche** (`Task<T>`) | L'unité de travail. Une pile, ordonnançable. On la `spawn`, on l'`await`. |
| **Suspension** | Un événement : la tâche rend son porteur et sera remise en file quand sa condition est prête. |
| **Porteur** | Un thread OS qui exécute une tâche. Il y en a ~N cœurs, créés au démarrage. |

**Mots bannis de la documentation et des messages d'erreur :**

- *coroutine* — désignait l'artefact de lowering (machine à états, frame de tas,
  `__state`), qui n'existe plus. Dire « tâche ».
- *future* — remplacé par tâche.
- *le monde async* / *le monde thread* — il n'y en a plus qu'un.
- *async fn* — n'existe plus.
- *coloré* / *coloration* — l'effet est inféré, jamais écrit.

**Un « générateur »** — une fonction qui rend plusieurs valeurs au fil de l'eau —
n'est pas une tâche. Axle n'en a pas ; le motif s'écrit avec une tâche et un
canal (§12.3). Si un `yield` est ajouté un jour, il se désucre vers exactement
ça, pas vers un quatrième concept.

---

# 4. `spawn`

## 4.1 Forme

```axle
spawn <appel>        // expression ; rend Task<T> où T est le retour de l'appel
```

L'opérande doit être un **appel de fonction**. `spawn x`, `spawn f`, `spawn (a+b)`
sont des erreurs de syntaxe.

```axle
let t : Task<string> = spawn http::get(url);
let u : Task<void>   = spawn logRotate(path);
```

## 4.2 Sémantique

- L'appel **démarre immédiatement**. Il n'y a pas de tâche paresseuse.
- Les arguments sont évalués **dans la tâche appelante**, avant le lancement.
- Le résultat est un `Task<T>`, qui est une **ressource** (§10, R1).
- L'ensemble d'erreurs de la fonction cible (`! IOException`) est porté par la
  tâche et relevé à l'`await`, pas au `spawn`.

## 4.3 Ce que `spawn` ne fait pas

- **Il ne crée pas de thread OS.** Dix mille `spawn` tournent sur ~N porteurs.
- Il ne garantit aucun placement. « Sur la boucle » ou « sur un cœur » n'est pas
  observable et ne doit apparaître dans aucune signature ni aucun nom.

## 4.4 Un appel sans `spawn`

Un appel ordinaire exécute et rend une valeur. Jeter une valeur de retour ne
lance rien.

```axle
http::get(url);               // exécute, jette la réponse. Ne lance rien.
spawn http::get(url);         // E0511 : Task<T> non disposé.
```

Le second cas est une erreur de compilation volontaire : lancer du travail sans
en prendre la responsabilité est précisément ce qu'on interdit.

---

# 5. `Task<T>`

## 5.1 Surface

```axle
await t                    : T          // la valeur, ou l'exception de la tâche
t.within(ms)               : Task<T>    // n'attend pas — compose
t.cancel()                 : Task<void> // demande ; awaitable pour l'arrêt effectif
t.isDone()                 : bool       // sonde, ne consomme pas
```

## 5.2 Combinateurs

```axle
Task::all(ts     : Task<T>[]) : Task<T[]>
Task::any(ts     : Task<T>[]) : Task<T>
Task::race(ts    : Task<T>[]) : Task<T>
Task::settled(ts : Task<T>[]) : Task<Result<T>[]>
```

| | Réussit quand | Échoue quand | Sort des perdantes |
|---|---|---|---|
| `all` | toutes réussissent | la première échoue (ordre du tableau) | annulées |
| `any` | la première qui réussit | toutes échouent → `AggregateException` | annulées |
| `race` | la première qui **termine**, quel qu'en soit l'issue | idem | annulées |
| `settled` | toujours | jamais | aucune, tout est joint |

Les combinateurs **consomment** leurs entrées : les tâches passées sont
transférées et ne doivent pas être disposées séparément. Le combinateur rend un
`Task<…>` qui est lui-même une ressource.

`Task::all` rend les résultats dans **l'ordre du tableau**, pas l'ordre
d'arrivée. Si plusieurs échouent, c'est l'exception d'indice le plus bas qui
ressort, même si une autre a échoué plus tôt.

## 5.3 `.within(ms)`

```axle
let body = await http::get(url).within(3000);
let first = await Task::any([a, b]).within(5000);
```

`.within` rend un `Task<T>`. Il **n'attend pas** — c'est ce qui le rend
composable, et c'est la correction de l'actuel `.timeout()`, une méthode qui
attendait en cachette et interdisait `await` devant elle (E0728).

Au dépassement : la tâche sous-jacente reçoit `cancel()`, et le `Task` rendu
échoue avec `TimeoutException`. **L'annulation étant coopérative (R3), le
dépassement du délai ne garantit pas l'arrêt immédiat du travail** — seulement
que l'appelant cesse d'attendre. Cette phrase doit figurer dans la doc de
`.within`.

## 5.4 Une tâche est à usage unique

Un second `await` sur la même tâche est E0510. Une tâche transférée (rendue,
passée, ajoutée à un groupe) n'appartient plus à l'appelant.

---

# 6. `TaskGroup`

## 6.1 Pourquoi

Attendre vingt tâches ne doit pas demander vingt lignes, et E0511 impose de
disposer chacune.

## 6.2 Surface

```axle
let g = new TaskGroup();
defer await g;                 // obligatoire — sinon E0511 sur g

g.add(spawn f(x));             // transfère la propriété au groupe
g.count()      : i32           // combien tournent encore
g.cancel()     : Task<void>    // annule tout ; awaitable
await g        : void          // joint tout
```

- `TaskGroup` est `Closeable` : le laisser tomber sans `await` ni `cancel` est
  E0511. Le `defer await g;` est donc à l'écran, sur tous les chemins.
- `await g` joint tout. Si une tâche a levé, la **première exception levée dans
  le temps** ressort ; les autres sont annulées, jointes, et leurs exceptions
  sont jointes à la première en tant que causes supprimées.
- Ajouter à un groupe déjà attendu est une erreur d'exécution
  (`IllegalStateException`).

## 6.3 Forme canonique

```axle
let g = new TaskGroup();  defer await g;
for (u of urls) { g.add(spawn fetch(u)); }
```

Deux lignes de cérémonie. C'est le plancher atteignable **sans closures** ; avec
elles, `await Task::all(urls.map(u => spawn fetch(u)))` tient en une (§16).

---

# 7. `Chan<T>` et `Sender<T>`

## 7.1 Le problème supprimé

Aujourd'hui un canal se ferme à la main, par sentinelle, **une par
consommateur** :

```axle
for (s of 0..4) { jobs.send(-1); }     // une sentinelle par worker
```

Si un worker meurt, une sentinelle reste et un worker attend à vie. S'il y en a
une de trop, un worker la lit et le suivant attend pour rien. C'est le bug le
plus fréquent de tout code à canaux, et il est structurel.

## 7.2 La solution : compter les senders

- `new Chan<T>()` crée un canal avec **zéro sender**. L'appelant n'en détient pas
  un par accident.
- `ch.sender()` en fabrique un. Un `Sender<T>` est une **ressource** : E0511
  garantit qu'il est disposé à la fin de la tâche qui le détient, **y compris par
  déroulement de pile sur une exception imprévue**.
- **Quand le dernier sender disparaît, le canal se ferme.**
- `for (x of ch)` se termine à ce moment-là.

Plus aucun `close()` à écrire, plus de sentinelle, plus de « une par worker », et
la terminaison est correcte par construction.

L'asymétrie — les senders sont comptés, pas les lecteurs — n'est pas arbitraire :
le signal de fin est « plus personne n'écrira », qui se déduit du nombre de
senders. Plusieurs lecteurs ne demandent aucun comptage.

## 7.3 Surface

```axle
// construction
new Chan<T>()              // borné, capacité 64 — le défaut sûr
new Chan<T>(4096)          // borné, explicite
Chan::unbounded<T>()       // pas de contre-pression ; verbeux exprès, et greppable

// lecture — Chan<T>
for (x of ch) { … }                 // jusqu'à la fermeture
ch.recv()      : Task<T>            // composable avec Task::any
ch.tryRecv()   : T?                 // null si vide — jamais une sentinelle
ch.isClosed()  : bool
ch.len()       : i32                // éléments en attente
ch.sender()    : Sender<T>

// écriture — Sender<T>
s.send(v)                           // suspend si plein : contre-pression
s.trySend(v)   : bool               // false si plein
s.clone()      : Sender<T>
s.close()                           // optionnel : la disposition suffit
```

Il n'y a **pas** de `send()` sur `Chan<T>` lui-même. Sinon le canal détiendrait un
sender implicite et ne se fermerait jamais.

## 7.4 La coercition `Chan<T>` → `Sender<T>`

Passer un `Chan<T>` là où un `Sender<T>` est attendu fabrique un sender.

```axle
fn scanFile(path : string, out : Sender<Finding>) : void { … }

spawn scanFile(p, found);          // au lieu de : spawn scanFile(p, found.sender())
```

- Deux passages produisent deux senders — le comportement voulu.
- Le type du paramètre affiche toujours `Sender<T>`, donc le lecteur sait.
- **C'est la seule conversion implicite de toute l'API.** Si elle est jugée trop
  magique, la retirer ne coûte que `.sender()` sur chaque site de spawn (§18).

## 7.5 La garantie qui remplace `select`

> **Une `recv()` annulée ne consomme jamais de valeur.**

Elle s'inscrit dans la file d'attente ; la désinscrire l'en retire sans rien
prélever.

Sans cette garantie, `Task::any([a.recv(), b.recv()])` perdrait le message de la
perdante, et il faudrait un `select`. Avec elle, `select` n'existe pas :

```axle
await Task::any([work.recv(), shutdown.recv()]);
```

C'est une garantie du runtime, pas du sucre. Elle coûte du travail
d'implémentation (inscription/désinscription atomique dans la file d'attente) et
elle achète la suppression d'un mot-clé.

## 7.6 Un timer est un canal

```axle
Chan::timer(ms)     : Chan<i64>     // un tick, puis fermeture
Chan::ticker(ms)    : Chan<i64>     // un tick toutes les ms, jusqu'à disposition
```

Permet le battement périodique sans construction dédiée :

```axle
await Task::any([job.recv(), Chan::timer(250).recv()]);
```

---

# 8. Synchronisation

## 8.1 `synchronized`

```axle
synchronized (account)   { account.balance -= x; }
synchronized (from, to)  { from.balance -= x; to.balance += x; }
```

Deux changements par rapport à 0.13.2, aucun mot-clé nouveau :

**(a) La forme sans clé est supprimée.** `synchronized { … }` prend aujourd'hui
un verrou pour **tout le processus** — un oubli de parenthèses sérialise le
programme entier, sans diagnostic. Erreur de compilation désormais.

**(b) Plusieurs objets dans l'en-tête**, pris dans un ordre canonique choisi par
le runtime (adresse ou identité stable). Le piège AB-BA que la doc actuelle
documente en douze lignes devient inécrivable :

```axle
// avant (doc 0.13.2) — 12 lignes, corps dupliqué, commentaire anti-deadlock
if (from.id < to.id) {
    synchronized (from) { synchronized (to) { /* 2 lignes */ } }
} else {
    synchronized (to) { synchronized (from) { /* les 2 mêmes */ } }
}

// après
synchronized (from, to) { from.balance -= x; to.balance += x; }
```

**Contrainte : aucune suspension dans le corps** (R2, §10). Vérifié à la
compilation.

## 8.2 Atomiques

```axle
Atomic<T>                    // T ∈ { i32, i64, bool, ptr }
a.get()  a.set(v)
a.add(d)                     // rend la nouvelle valeur
a.swap(v)                    // rend l'ancienne
a.compareAndSet(exp, new)    : bool
```

**Le CAS entier est obligatoire.** En 0.13.2, seul `AtomicBoolean` porte
`compareAndSet` — ce qui rend **inécrivable tout algorithme lock-free** :
compteur avec plafond, file lock-free, compteur de version, seqlock. Un
`AtomicI32` avec seulement `addAndGet` est un compteur, pas une primitive de
concurrence.

En attendant les génériques : ajouter `compareAndSet`, `swap` à `AtomicI32` et
`AtomicI64`, avec la même orthographe des deux côtés.

## 8.3 Reste de `std::concurrent`

| Type | Sort |
|---|---|
| `Semaphore` | conservé. `acquire()` / `tryAcquire()` / `release()`. Suspend. |
| `CountDownLatch` | conservé. `wait()` rend un `Task<void>` → `await latch.wait().within(ms)`. |
| `ReentrantLock` | conservé pour `tryLock`. `defer unlock()`. |
| `ReadWriteLock` | conservé. |
| `BoundedChannel` / `UnboundedChannel` | **supprimés** → `Chan<T>`. |
| `ThreadPoolExecutor` | **supprimé.** `execute()` lève `UnsupportedOperationException`. |
| `Thread` (dans `std::concurrent`) | **supprimé** ; remplacé par `std::sys::Thread` (§9). |

Une classe livrée qu'on ne peut pas appeler coûte une page de doc et un
utilisateur déçu. Avec `TaskGroup` + `Chan<T>`, un pool tient en six lignes.

---

# 9. Threads OS bruts

## 9.1 Quand c'en est un

Quatre cas, et ils sont rares :

1. **Affinité de thread exigée par une bibliothèque C** — un contexte OpenGL
   appartient au thread qui l'a créé ; COM en STA ; sur macOS la boucle
   d'événements doit être sur le thread principal.
2. **Stockage thread-local dans une bibliothèque C** — si une tâche migre de
   porteur entre deux appels, elle lit l'état d'un autre.
3. **Temps réel** — un thread audio a besoin de `SCHED_FIFO` et d'un cœur
   épinglé, pas d'un ordonnanceur coopératif.
4. **Boucle bloquante longue et prévisible** — inutile de faire tourner le
   superviseur pendant huit heures ; le dire une fois.

## 9.2 Surface

```axle
use std::sys::Thread;

let th = Thread::start(renderLoop, ctx);
defer th.join();

Thread::start(f, arg,
              priority : Realtime,      // Normal | High | Realtime
              pin      : 3,             // cœur ; -1 = libre
              stack    : 256 * KB,
              name     : "audio")       : Thread
th.join()    : Task<void>               // suspend la tâche appelante
th.isAlive() : bool
Thread::current() : ThreadId
```

## 9.3 Garanties exigées du runtime

Sans ces trois clauses, `Thread` est une île et l'échappatoire est inutilisable.

**(a) Un `send` depuis un thread brut réveille une tâche suspendue.** Un
`Sender<T>` traverse la frontière.

**(b) Une exception qui s'échappe de la fonction du thread est capturée et
relevée au `join()`**, comme pour une tâche. Ses ressources — dont ses
`Sender<T>` — sont disposées par déroulement de pile, donc les canaux qu'il
alimentait se ferment.

**(c) `th.join()` suspend la tâche appelante**, il ne bloque pas le porteur.

## 9.4 Pas d'alias syntaxique

Il n'y aura ni `thread f(x)`, ni `spawn(os) f(x)`, ni `spawn!`. Raisons :

- **Le coût diffère d'un facteur ~2000** (4 Ko contre 8 Mo). Deux opérations dont
  les coûts diffèrent à ce point doivent se ressembler le moins possible.
- **`grep Thread::` doit répondre en une seconde** à « combien de threads OS ce
  programme crée-t-il ? ». Un alias d'une syllabe rend la question incalculable.
- **`spawn` est un mot-clé du langage ; `Thread::start` est une fonction de
  bibliothèque.** C'est la bonne hiérarchie — comme `Mem::take` à côté des
  tableaux. Un mot-clé pour la voie de garage l'inverserait.
- Deux lignes plus un import, une ou deux fois dans un programme de 5 000 lignes,
  ne sont pas un coût. Et `use std::sys::Thread` en tête de fichier annonce ce que
  fait ce fichier.

## 9.5 Ce qui n'est pas un thread OS

- **Le parallélisme CPU** : `spawn` suffit. N porteurs = N cœurs.
- **Limiter le parallélisme matériel** : `Runtime::carriers(n)` au démarrage.
- **Limiter la concurrence logique** : `new Semaphore(n)`.

Les deux derniers sont distincts et il faut le dire : le premier limite les
cœurs, le second limite les tâches en vol — utile quand la contrainte est le
serveur d'en face, pas le CPU.

---

# 10. Les quatre règles

Quatre, contre douze codes d'erreur en 0.13.2. Chacune se reconstruit depuis un
fait.

## R1 — Les poignées sont des ressources

`Task<T>`, `TaskGroup`, `Sender<T>` et `Thread` doivent être disposés sur tous les
chemins. Les laisser tomber est **E0511**, le mécanisme déjà utilisé pour
`Closeable`.

Dispositions valides d'un `Task<T>` :

```axle
let v = await t;      // attendre
g.add(t);             // confier à un groupe
return t;             // transférer à l'appelant
t.cancel();           // renoncer
```

*Pourquoi :* sans propriétaire unique, une tâche est attendue deux fois ou
jamais, et un canal ne se ferme jamais.

*Ce que ça achète :*
- aucune tâche orpheline n'est écrivable ;
- **chaque jointure est visible** — il y a toujours un `await` ou un `add` à
  l'écran, jamais de blocage implicite au retour de fonction ;
- rien de nouveau à apprendre : c'est la règle des ressources, sur une ressource
  de plus.

## R2 — Pas de suspension dans un `synchronized`

Le corps d'un `synchronized` ne peut contenir aucune opération de la table §2.3
marquée « suspend ». Vérifié par propagation d'effet à travers le graphe
d'appels.

*Pourquoi :* un verrou tenu à travers une suspension sérialise l'ordonnanceur
pour la durée d'une I/O — la tâche rend son porteur en gardant le verrou, et
toutes les autres qui le demandent se bloquent.

*C'est la seule partie d'E0722 qui était juste.* Les parties `defer` et
`try-finally` étaient des bugs : un `defer` qui ne peut pas attendre force à
dupliquer la fermeture sur chaque chemin de sortie, ce qu'on voit dans l'exemple
d'écho de la doc 0.13.2 où `peer.close()` est écrit deux fois.

*Forme du diagnostic :* voir §11.2. Il doit montrer la **chaîne d'appels
complète**, parce que la fonction fautive peut être à trois niveaux de là.

## R3 — L'annulation est coopérative

`cancel()` pose un drapeau, observé **aux points de suspension**. Une tâche
arrêtée dans un appel `extern "C"` opaque termine cet appel avant de s'en
apercevoir.

*Pourquoi :* on ne peut pas interrompre un syscall opaque. Un thread dans
`getaddrinfo` y reste jusqu'au bout.

*Conséquences à documenter, pas à cacher :*
- `.within(ms)` borne **l'attente de l'appelant**, pas la durée du travail ;
- `Task::any` annule les perdantes, mais une perdante bloquée dans un syscall
  occupe encore sa ressource jusqu'au retour. **C'est dans la doc de
  `Task::any`**, en toutes lettres.
- `await t.cancel()` est la forme qui attend l'arrêt effectif.

## R4 — Les arguments d'un `spawn` sont possédés ou partagés

*Pourquoi :* la tâche survit à l'expression qui l'a lancée ; une référence
empruntée à l'appelant peut mourir avant elle.

C'est la seule survivance d'E0729, et **elle n'a plus de liste blanche** : il n'y
a plus de thunk `extern "C" fn(*mut u8) -> i64` qui élargit le résultat en un mot
machine, donc `ptr<T>`, un `Range`, un nullable, un vecteur SIMD traversent tous,
du moment qu'ils sont possédés.

---

# 11. Codes d'erreur

## 11.1 Bilan

| Code | 0.13.2 | Après |
|---|---|---|
| E0510 | double `.join()` / `await` | **conservé** — une poignée est à usage unique |
| E0511 | `Closeable` non fermé | **étendu** à `Task`, `TaskGroup`, `Sender`, `Thread` |
| E0719 | mauvais verbe pour le monde | **supprimé** — un seul type, un seul verbe |
| E0721 | `await` dans une boucle | **supprimé** — une pile a des boucles |
| E0722 | `await` dans `defer` / `try-finally` / `synchronized` | **réduit** aux seuls `synchronized` (R2) |
| E0723 | `async fn main` | **supprimé** — `async fn` n'existe plus |
| E0725 | arène dans `async fn` | **supprimé** — les locales sont sur une pile |
| E0726 | `async fn` sans suspension | **supprimé** |
| E0728 | `await` d'un non-futur | **supprimé** — `.within` rend un `Task` |
| E0729 | résultat non portable | **réduit** à R4, sans liste blanche |
| E0734 | closure capturante vers `spawn` | **conservé** tant que les closures n'existent pas ; à revoir avec R4 |
| E0738 / E0739 | `await all` mal formé | **supprimés** — ce sont des fonctions |

## 11.2 Forme des diagnostics

**E0511 sur un `Task` :**
```
E0511: la tâche lancée ici n'est disposée sur aucun chemin
  --> fetch.axle:31:9
   |
31 |         spawn scanFile(p, found);
   |         ^^^^^^^^^^^^^^^^^^^^^^^^ Task<void> abandonné
   |
   = une tâche doit être attendue (`await t`), confiée (`g.add(t)`),
     transférée (`return t`) ou annulée (`t.cancel()`)
   = suggestion : `let g = new TaskGroup(); defer await g;` puis
     `g.add(spawn scanFile(p, found));`
```

**E0722 sous verrou** — doit montrer la chaîne, c'est le point entier :
```
E0722: une suspension n'est pas permise sous `synchronized`
  --> cache.axle:41:17
   |
40 |     synchronized (cache) {
41 |         let v = fetchFromDisk(key);
   |                 ^^^^^^^^^^^^^^^^^^ peut suspendre
   |
   = fetchFromDisk (disk.axle:12)
       → File::read (std/io/file.axle:88)
       → suspend sur l'I/O
   = un verrou tenu à travers une suspension sérialise l'ordonnanceur
   = sortez la lecture du verrou, ou relisez sous verrou après coup
```

C'est la réponse concrète à « comment je vois qu'une fonction suspend ? » : pas
en lisant chaque signature, mais **au moment où le fait a une conséquence**, avec
la chaîne complète — ce qu'une signature colorée ne donne pas.

---

# 12. Recettes

## 12.1 N tâches, un résultat chacune

```axle
fn fetchAll(urls : string[]) : Page[] ! IOException {
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetch(u)); }
    return await Task::all(jobs);
}
```

Dix URL = dix tâches = **zéro thread créé**. Les dix sockets sont en vol
simultanément. (En 0.13.2, `HttpClient::getAsync` les met en file sur un pool
fixe de 4 : elles partent quatre à la fois.)

## 12.2 Avec un délai global et une tolérance aux échecs

```axle
fn fetchAll(urls : string[]) : Result<Page>[] {
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetch(u).within(FETCH_MS)); }
    return await Task::settled(jobs);      // ne lève jamais
}
```

## 12.3 Flux de la tâche vers l'appelant (le motif « générateur »)

```axle
fn scanFile(path : string, out : Sender<Finding>) : void {
    for (line of File::lines(path)) {
        if (isSuspicious(line)) { out.send(Finding { path: path, line: line }); }
    }
}   // `out` est disposé ici — y compris si la fonction sort par exception

fn scanAll(paths : string[]) : i32 {
    let found = new Chan<Finding>();
    let g     = new TaskGroup();  defer await g;

    for (p of paths) { g.add(spawn scanFile(p, found)); }

    let n = 0;
    for (f of found) { println("${f.path}:${f.line}"); n += 1; }
    return n;
}
```

Zéro `close()`, zéro sentinelle, zéro compteur. La boucle de lecture s'arrête
quand le dernier `Sender` a disparu. Si `scanFile` lève sur un fichier, son
sender est disposé par déroulement de pile, la boucle continue avec les autres,
et l'exception ressort au `await g`.

## 12.4 File de travail partagée (pool)

```axle
fn worker(jobs : Chan<Job>, out : Sender<Result>) : i32 {
    let done = 0;
    for (j of jobs) { out.send(run(j)); done += 1; }
    return done;
}

fn runPool(all : Job[]) : Result[] {
    let jobs    = new Chan<Job>(32);
    let results = new Chan<Result>(32);
    let pool    = new TaskGroup();  defer await pool;

    for (i of 0..4) { pool.add(spawn worker(jobs, results)); }

    {
        let tx = jobs.sender();  defer tx.close();
        for (j of all) { tx.send(j); }       // suspend si plein : contre-pression
    }   // fermeture → les 4 workers sortent de leur boucle

    let out : Result[] = [];
    for (r of results) { out.push(r); }      // finit quand les 4 workers ont fini
    return out;
}
```

## 12.5 Acteur — une tâche à qui l'on parle

```axle
fn geocoder(req : Chan<string>, out : Sender<Point>) : void {
    for (q of req) { out.send(lookup(q)); }
}

fn main() : i32 {
    let req = new Chan<string>();
    let rep = new Chan<Point>();

    let t  = spawn geocoder(req, rep);   defer await t;
    let tx = req.sender();               defer tx.close();

    tx.send("rue de la Loi 16, Bruxelles");
    let p = await rep.recv();
    println("${p.lat}, ${p.lon}");
    return 0;
}
```

La fermeture de `tx` termine la boucle du geocoder, qui dispose son sender, qui
ferme `rep`. La chaîne d'arrêt se déroule seule, dans le bon ordre, sans
orchestration.

## 12.6 Serveur — dix mille connexions

```axle
fn echoServer(port : i32) : void ! IOException {
    let srv = new ServerSocket(port);
    srv.bind();
    let clients = new TaskGroup();  defer await clients;

    while (srv.isOpen()) {
        clients.add(spawn session(srv.accept()));
    }
}

fn session(peer : Socket) : void ! IOException {
    defer peer.close();
    while (true) {
        let msg = peer.read(1024);
        if (msg.length == 0) { return; }
        peer.write(msg);
    }
}
```

**Pas un `await`, pas un `async`, pas un `Future` dans `session`** — et pourtant
chaque `read` suspend la tâche, inscrit le fd au réacteur et rend le porteur. Dix
mille sessions sur huit porteurs.

À comparer avec 0.13.2 : `async fn` obligatoire, `while` interdit dedans (E0721)
donc récursion terminale, donc `peer.close()` dupliqué sur deux chemins parce que
`defer` ne peut pas attendre (E0722), plus six lignes de commentaire d'excuse.

## 12.7 Arrêt propre sur signal

```axle
fn serve(port : i32, shutdown : Chan<void>) : void ! IOException {
    let srv     = new ServerSocket(port);
    let clients = new TaskGroup();  defer await clients;

    while (true) {
        let next = await Task::any([srv.accept(), shutdown.recv()]);
        if (next.isShutdown()) { break; }
        clients.add(spawn session(next.socket()));
    }
    srv.close();
}   // `await clients` laisse les sessions en cours se terminer
```

Ici la garantie §7.5 est essentielle : l'`accept()` perdant est annulé sans avoir
consommé de connexion.

## 12.8 Battement périodique

```axle
fn progress(done : Chan<Job>, total : i32) : void {
    let seen = 0;
    let tick = Chan::ticker(250);  defer tick.close();
    while (seen < total) {
        let e = await Task::any([done.recv(), tick.recv()]);
        if (e.isJob()) { seen += 1; } else { println("  … ${seen}/${total}"); }
    }
}
```

**Ne jamais** écrire la version à compteur atomique :

```axle
while (settled.get() < total) { Clock::sleep(250); … }   // ← INTERBLOCAGE
```

Si un chemin d'erreur imprévu saute l'incrément, la boucle ne se termine jamais.
La terminaison doit dépendre de la fermeture d'un canal, jamais d'un compteur
applicatif.

## 12.9 Pipeline à trois étages

```axle
fn pipeline(path : string) : i64 ! IOException {
    let raw    = new Chan<string>(64);
    let hashed = new Chan<i64>(64);
    let g      = new TaskGroup();  defer await g;

    g.add(spawn readLines(path, raw));        // dispose son sender → ferme raw
    g.add(spawn hashLines(raw, hashed));      // sort sur la fermeture de raw,
                                              // dispose son sender → ferme hashed
    let sum = 0;
    for (h of hashed) { sum += h; }
    return sum;
}
```

Trois étages, deux fermetures en cascade, aucune coordination écrite.

## 12.10 Thread OS brut + canal vers les tâches

```axle
use std::sys::Thread;

fn audioMain(out : Sender<Sample>) : void {
    while (running()) { out.send(readFromDevice()); }
}

fn meterLoop() : void {
    let audio = new Chan<Sample>(4096);
    let th = Thread::start(audioMain, audio, priority: Realtime, pin: 3);
    defer th.join();

    for (s of audio) { meter.update(s); }    // une tâche ordinaire consomme
}
```

Repose sur les garanties §9.3 (a) et (b).

## 12.11 Limiter la concurrence sans limiter les cœurs

```axle
fn crawl(urls : string[]) : Page[] {
    let permits = new Semaphore(8);          // 8 requêtes en vol, pas 8 cœurs
    let jobs : Task<Page>[] = [];
    for (u of urls) { jobs.push(spawn fetchLimited(u, permits)); }
    return await Task::all(jobs);
}

fn fetchLimited(url : string, permits : Semaphore) : Page ! IOException {
    permits.acquire();
    defer permits.release();
    return fetch(url);
}
```

---

# 13. Anti-patterns

| À ne pas écrire | Pourquoi | À la place |
|---|---|---|
| `while (t.isDone() == false) { … }` | attente active : un cœur à 100 % | `await t`, ou `Task::any` avec un ticker |
| terminaison sur compteur atomique | un chemin d'erreur saute l'incrément → interblocage | fermeture de canal (§12.8) |
| `for (i of 0..100) { spawn h(sem); }` pour un parallélisme de 8 | correct ici (les tâches sont légères), **mais était un désastre en 0.13.2** où `spawn` créait 100 threads | `Semaphore` (§12.11) |
| I/O sous `synchronized` | R2 — refusé à la compilation | sortir la lecture du verrou |
| `Chan::unbounded` par défaut | croissance sans bornes, OOM sous charge | `new Chan<T>()` |
| `tryRecv()` en boucle | attente active | `for (x of ch)` ou `await ch.recv()` |
| sentinelle `-1` pour l'arrêt | se confond avec une valeur légitime ; une par worker | disposition des senders |
| `.within(ms)` en croyant borner le travail | R3 : borne l'attente, pas le travail | `await t.cancel()` si l'arrêt effectif compte |
| `Thread::start` pour du parallélisme CPU | 8 Mo de pile pour ce que `spawn` fait en 4 Ko | `spawn` |
| deux requêtes concurrentes vers des ressources partagées limitées (apex + `www`) | la perdante occupe un permis jusqu'au bout (R3) | une seule requête, ou compter le coût |

---

# 14. Migration depuis 0.13.2

## 14.1 Table de correspondance

| 0.13.2 | Après |
|---|---|
| `spawn f(x)` → `Task<T>` | `spawn f(x)` → `Task<T>` — **même écriture, coût différent** |
| `async fn f()` | `fn f()` |
| `f(x)` (fabrique un `Future` paresseux) | `spawn f(x)` |
| `Future<T>` | `Task<T>` |
| `t.join()` | `await t` |
| `await f` | `await t` |
| `f.timeout(ms)` | `await t.within(ms)` |
| `HttpClient::request(u).timeoutMillis(n).get()` | `await spawn http::get(u).within(n)` |
| `latch.waitForWithTimeout(ms)` | `await latch.wait().within(ms)` |
| `await all fs` / `Async::all(fs)` | `await Task::all(ts)` |
| `t.isAlive()` | `t.isDone()` (sens inversé) |
| `readAsync` / `acceptAsync` / `getAsync` / `dnsResolveAsync` | `read` / `accept` / `http::get` / `dns::resolve` |
| `HttpClient::get(url)` (bloquant) | `http::get(url)` — inchangé |
| `BoundedChannel(n)` | `new Chan<T>(n)` |
| `UnboundedChannel()` | `Chan::unbounded<T>()` |
| `ch.send(v)` | `ch.sender().send(v)` — ou la coercition §7.4 |
| `ch.receive()` | `await ch.recv()` |
| `ch.tryReceive()` (0 = vide) | `ch.tryRecv() : T?` |
| sentinelle `-1` × N workers | disposition des senders |
| `synchronized { … }` | **erreur** — nommer l'objet |
| `synchronized (a) { synchronized (b) { … } }` | `synchronized (a, b) { … }` |
| `AtomicI32.incrementAndGet()` | `Atomic<i32>.add(1)` |
| `ThreadPoolExecutor` | `TaskGroup` + `Chan<T>` |
| `Thread` (`std::concurrent`) | `std::sys::Thread` |

## 14.2 Le point sensible

`spawn f(x)` s'écrit pareil et ne garantit plus un thread OS dédié. **Ce qui
comptait — une tâche qui bloque ne gèle personne — est préservé** par le
superviseur (§2.2, cas C).

Les cas qui changent de comportement sont exactement ceux du §9.1 : affinité de
thread, TLS C, temps réel. Ils doivent être migrés vers `std::sys::Thread`.
`grep -n "spawn " | xargs` sur les fonctions qui touchent du FFI graphique,
audio ou COM donne la liste.

## 14.3 Ordre

Deux étapes possibles sans toucher au backend, puis le reste.

**Étape 1 — doc et stdlib, sans compilateur.**
- Trancher les contradictions de la doc 0.13.2 : les fichiers classés dans les
  deux mondes sur la même page ; le pool d'offload de 4 annoncé en en-tête puis
  démenti vingt lignes plus bas ; la section « Timeouts » dont l'exemple
  n'utilise pas `.timeout()` ; l'intro d'async-io qui promet `Future<T>` quand sa
  table HTTP rend `Task<string>` ; `connectAsync` qui passe par le réacteur avec
  une IP et par le pool avec un nom d'hôte.
- Réécrire les exemples fautifs : l'attente active de `.isAlive()`, les 100
  `spawn` du `Semaphore`, `out.send(v * 2654435761)` dans un canal `i32` (la
  constante dépasse 2³¹−1), `while (!line.isEmpty())` comme détection de fin de
  fichier.
- Supprimer `synchronized` sans clé. Retirer `ThreadPoolExecutor` et `Thread`
  morts. Ajouter le CAS entier.

**Étape 2 — le modèle, puis la surface. Dans cet ordre, jamais l'inverse.**

> **On ne peut pas unifier la surface sans unifier le modèle.**

Fusionner `Task` et `Future` en laissant deux moteurs réellement différents ne
supprime pas la différence : **elle la rend invisible**. Le développeur perd son
dernier indice et le langage devient plus dangereux, pas moins. Les tâches avec
pile d'abord ; le type unique, le verbe unique et la suppression du suffixe
`*Async` ensuite.

---

# 15. Notes d'implémentation

## 15.1 Piles

- 4 Ko initiaux. Croissance par doublement jusqu'à un plafond configurable
  (défaut 1 Mo), soit par pages de garde + recopie, soit par piles segmentées.
- Repère mémoire : **10 000 tâches ≈ 40 Mo** contre ~3 Mo pour 10 000 frames de
  coroutine sans pile. C'est le seul avantage réel du stackless et il doit être
  assumé (§18).
- Les piles libérées vont dans un pool par porteur, pour éviter `mmap` à chaque
  `spawn`.

## 15.2 Ordonnanceur

- Un porteur par cœur au démarrage ; `Runtime::carriers(n)` pour régler.
- File locale par porteur + vol de travail, pour éviter la contention d'une file
  globale.
- Une tâche prête va d'abord dans la file du porteur qui l'a réveillée
  (localité de cache).

## 15.3 Réacteur

Inchangé par rapport à 0.13.2 : epoll / kqueue / IOCP, inscription oneshot par
fd, réveil uniquement des tâches dont le fd a été signalé.

Deux corrections par rapport à l'existant :
- le pool d'offload fixe à 4 threads pour DNS et HTTP disparaît : ces appels
  deviennent des tâches ordinaires, et le cas C est traité par le superviseur.
  **Ça retire la limite de débit de 4 opérations bloquantes simultanées**, que la
  doc actuelle mentionne en en-tête et jamais au point d'usage.
- le plafond de 50 ms sur l'attente noyau n'est plus nécessaire pour re-sonder
  les dépendances passivement prêtes (jointure de thread, job d'offload) :
  celles-ci réveillent explicitement.

## 15.4 Superviseur (cas C)

- Chaque porteur publie un compteur de progression et un drapeau « dans un appel
  externe », posés au franchissement d'une frontière `extern "C"`.
- Un thread superviseur échantillonne (~1 ms). Si un porteur est dans un appel
  externe depuis plus du seuil (**défaut 10 ms**, configurable), il crée un
  porteur de remplacement et retire celui-ci du décompte.
- Au retour de l'appel, le porteur d'origine se remet en file ; le nombre de
  porteurs actifs revient à la cible, les surnuméraires sont recyclés.
- Le franchissement de frontière est **déjà connu du compilateur** : Axle a
  `extern "C" from "…"`, donc toutes les frontières sont nommées. C'est un
  avantage réel sur la plupart des runtimes.

## 15.5 Frontière FFI et piles

Une petite pile qui appelle du C profond déborde. À la frontière `extern "C"`,
basculer sur une pile système (64–512 Ko) tirée d'un pool. Le compilateur connaît
tous les sites, donc l'insertion est mécanique et sans faux positifs.

## 15.6 Annulation

- Un drapeau atomique par tâche.
- Vérifié à l'entrée de chaque point de suspension (table §2.3) : si posé, le
  point lève `CancelledException` au lieu de suspendre.
- Le déroulement exécute les `defer`, ce qui dispose senders, verrous et
  poignées — d'où la fermeture en cascade des canaux.
- `await t.cancel()` suspend jusqu'à la terminaison effective.

## 15.7 Canal : le comptage de senders

- Compteur atomique de senders sur le canal. `sender()` et `clone()`
  l'incrémentent ; la disposition le décrémente.
- Transition 1 → 0 : marquer fermé, réveiller tous les lecteurs en attente.
- **Garantie §7.5** — une `recv()` annulée ne consomme rien : l'inscription du
  lecteur dans la file d'attente et le prélèvement de la valeur doivent être une
  seule opération atomique, ou la désinscription doit se faire avant tout
  prélèvement. C'est le point délicat de l'implémentation, et c'est lui qui
  permet de ne pas avoir de `select`.

## 15.8 Ce qui disparaît du codegen

- Le lowering en machine à états (`__state` en mot 0, frame de tas, dispatch au
  resume).
- Le thunk `extern "C" fn(*mut u8) -> i64` et l'élargissement du résultat en un
  mot machine — **c'est lui qui imposait la liste blanche E0729**, donc qu'un
  `Range` ne puisse pas traverser un `join`, ce qui n'a aucune justification
  conceptuelle.
- La propagation de la couleur `async` dans les signatures. L'effet « peut
  suspendre » est toujours calculé, mais seulement pour vérifier R2.

---

# 16. Dépendances langage

Rien de tout ceci ne s'écrit sans deux fonctionnalités absentes.

## 16.1 Génériques utilisateur — bloquant

`Chan<T>`, `Sender<T>`, `Task<T>`, `TaskGroup`, `Atomic<T>`, `Result<T>` en
demandent tous. Il n'y a **aucune déclaration générique** dans les 28 605 lignes
de smalt + voxel + netaudit — seulement les builtins `ptr<T>`, `malloc<T>`,
`sizeof<T>`, `Task<T>`.

C'est la cause directe du canal limité aux `i32`, et donc de cinq symptômes en
chaîne : sentinelle, `-1`, une par worker, `tryReceive` ambigu, et l'exemple de
pipeline de la doc qui envoie `line.length` au lieu de la ligne parce qu'il ne
peut pas envoyer la ligne.

**Une grande partie du désordre de la concurrence n'est pas un problème de
concurrence.**

## 16.2 Trait d'itération — bloquant

`for (x of ch)` demande un protocole d'itération utilisateur. Aujourd'hui `for …
of` ne marche que sur des ranges et des tableaux builtin.

## 16.3 Closures — non bloquant, mais c'est le plancher de verbosité

Sans closures, la cérémonie minimale est de deux lignes :

```axle
let g = new TaskGroup();  defer await g;
for (u of urls) { g.add(spawn fetch(u)); }
```

Avec :

```axle
let pages = await Task::all(urls.map(u => spawn fetch(u)));
let found = Chan::fanOut<Finding>(paths, (p, out) => scanFile(p, out));
```

**La verbosité qui reste n'est pas de la verbosité de concurrence, c'est de la
verbosité de langage.** Inventer de la syntaxe de canal pour la compenser
reviendrait à corriger le symptôme au mauvais endroit.

---

# 17. Liste de contrôle

À repasser après chaque changement. Toute réponse « oui » est une régression.

- [ ] Deux types pour « une valeur plus tard » ?
- [ ] Deux verbes pour récupérer cette valeur ?
- [ ] Deux orthographes pour un délai ?
- [ ] Le nom d'une fonction de la stdlib révèle-t-il son moteur d'exécution ?
- [ ] Une opération a-t-elle une sémantique différente selon la fonction qui
      l'entoure ?
- [ ] Une construction ordinaire — jeter une valeur, oublier des parenthèses —
      lance-t-elle du travail ou prend-elle un verrou sans le dire ?
- [ ] Un blocage se produit-il sans qu'un mot du code le dise ?
- [ ] Une API renvoie-t-elle une sentinelle confondable avec une valeur
      légitime ?
- [ ] La terminaison d'une boucle dépend-elle d'un compteur applicatif plutôt
      que de la fermeture d'un canal ?
- [ ] Une classe livrée lève-t-elle `UnsupportedOperationException` ?
- [ ] Une restriction existe-t-elle sans qu'on puisse reconstruire sa raison ?
- [ ] Une garantie est-elle promise — annulation, parallélisme, débit — sans que
      l'implémentation puisse la tenir ?
- [ ] **Un type unique est-il posé au-dessus de deux sémantiques réellement
      différentes ?**

---

# 18. Questions ouvertes

Points où la décision n'est pas tranchée et où l'implémentation doit revenir vers
la conception.

**(a) La coercition `Chan<T>` → `Sender<T>` (§7.4).** C'est la seule conversion
implicite de l'API. Elle retire un `.sender()` par site de spawn. Si elle est
jugée trop magique, la retirer ne coûte que ça.

**(b) Le seuil du superviseur (§15.4).** 10 ms est un point de départ. Trop bas :
des porteurs créés pour rien. Trop haut : des à-coups de latence. À mesurer sur
un vrai programme mixte.

**(c) Le plafond mémoire.** 40 Mo pour 10 000 tâches est acceptable pour la cible
« un développeur qui ne voulait pas apprendre Rust ». Si la cible devient « un
million de connexions par machine », il faut **garder deux types honnêtement
nommés** plutôt qu'un type unique par-dessus deux sémantiques — c'est la ligne
finale de la liste de contrôle.

**(d) Une annotation optionnelle `suspends`.** Tentante pour verrouiller un
contrat de bibliothèque : « cette fonction ne suspendra jamais, vous pouvez
l'appeler sous verrou ». Risque : deux dialectes, l'un annoté l'autre pas —
exactement l'incohérence qu'on retire. **Recommandation : ne pas l'ajouter au
départ.** On peut l'ajouter dans six mois ; on ne peut pas la retirer une fois
qu'elle est écrite dans du code.

**(e) `TaskGroup` avec limite de concurrence.** `new TaskGroup(max: 8)` ferait le
travail de `Semaphore` dans le cas courant. Tentant, mais ça donne deux façons de
limiter la concurrence. À trancher.

**(f) Priorités de tâches.** Non traitées ici. Si elles arrivent, elles doivent
être une propriété de la tâche à son lancement, pas un second type.
