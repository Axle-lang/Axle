# Suspension (`parks`) séparée de la clause d'exceptions (`!`)

Périmètre : lecture seule du dépôt Axle et de `syntax-dx/`. Rien n'a été modifié, aucun cargo ni git lancé.
Le croquis de syntaxe cible est dans `snippet.axle` (même dossier). Il n'est pas compilé.

## 1. Verdict

`parks` n'a rien à faire dans la clause `!`. Le compilateur le sait déjà comme un fait **dérivé**,
pas comme un effet déclaré : il ne figure dans aucune grammaire utilisateur. La synthèse écrit une
syntaxe qui n'existe pas, et dans la liste `!` elle la ferait lire comme un nom de type.

**Option recommandée : un modificateur d'en-tête `parks`** (au même rang que `pub`, `static`, `async`),
écrit à la frontière seulement quand la fonction parque, vérifié dans les deux sens, inféré à l'intérieur.

**Règle en une phrase** : `parks` dit qu'une fonction synchrone peut bloquer la tâche qui l'appelle ;
il s'écrit dans l'en-tête, seulement aux frontières (`pub`, `extern`, méthode de trait) quand la fonction
parque, ne s'écrit jamais sur une `async fn`, n'entre jamais dans `!` ni dans le type de retour, et le
site d'appel ne le marque pas.

## 2. État réel, vérifié dans le dépôt

| Fait | Preuve |
|---|---|
| `parks` n'est pas un mot du parseur ni de l'AST. Dans `! IoError, parks`, c'est un nom de type résolu comme une exception (à confirmer au premier essai). | `git grep parks -- crates/1-* crates/*/axle_parser crates/*/axle_ast` : aucun token. |
| Le seul écrit existant est `@wait(parks)`, réservé au stdlib. Un programme qui l'écrit reçoit **E0011**. Sur une fonction **avec corps**, **E0012**. | `crates/0-base/axle_ast/src/declaration/annotation.rs:63` (« Written by the stdlib only »), `tests/samples/compile_fail/annotations/a_program_cannot_declare_a_wait.axle`, `docs/internal/errors/codes/concurrency.md` L220-235. |
| Le parquage est **dérivé** : une fonction sync parque si elle contient un `await`, entre dans un `synchronized`, ou appelle un natif `@wait(parks)`. La fermeture transitive est un point fixe. | `crates/2-sema/axle_sema_facts/src/call/suspending/derive.rs` (en-tête et L26) ; `docs/internal/errors/codes/concurrency.md` « What parks a plain frame — the seeds ». |
| `async fn` ne parque pas sa pile : son suspend appartient à l'`await` de l'appelant. Un appel depuis une `async fn` vers un parquant est refusé (**E0767**), les entrées `synchronized` aussi. | `derive.rs` L26 ; `docs/public/concurrency/async-io.md` L134-160 ; `docs/internal/errors/catalogue.md` L180. |
| `await` dans un `synchronized` d'une `async fn` : **E0722** ; hors `async fn`, rien ne le refuse (« keeping the section free of waits is your job »). | `docs/internal/errors/catalogue.md` L135 ; `docs/public/concurrency/concurrency-primitives.md` L244-250. |
| La clause `!` ne porte que des **types d'exception**. Un `throw` non déclaré dans `!` est E0005. La clause est « required ». | `docs/public/errors/error-handling.md` L122-127, L322-325. |
| Il n'existe pas d'alias de type dans la doc publique du langage. Un alias de liste d'exceptions serait une nouveauté. | recherche `alias` sur `docs/public/language/` : aucun alias de type. |
| Pas de type `Never` divergent : `panicMsg` est typé `: void`. | `docs/public/errors/error-handling.md` L851. |
| Les types de fonction n'ont pas d'effets (la raison est l'ABI des valeurs de fonction). | `docs/internal/errors/failure-transport.md` L96-112 (tableau « the plain signature »). |
| Le mode de démarrage est au site d'appel (`spawn`, `async`, `thread`, `await`, `detach`). | `syntax-dx/SYNTHESE.md` R5, à jour du compilateur. |

Conséquence : aujourd'hui, aucune fonction utilisateur ne peut écrire son parquage. La visibilité
demandée par R6 (« que la signature dise qu'une fonction peut suspendre la tâche ») est donc une
**nouvelle écriture**, pas un déplacement de l'existant.

## 3. Les deux axes, dans une table

| Axe | Question | Source aujourd'hui | Emplacement cible |
|---|---|---|---|
| Exceptions | Ce qui peut sortir par la voie d'exception | `!` écrit, vérifié (E0005) | `!` (inchangé) |
| Parquage | Ce qui peut bloquer la tâche courante | dérivé ; `@wait(parks)` stdlib seul | modificateur d'en-tête `parks` |
| Suspension de coroutine | Ce qui rend la main à la boucle | `async` + `await` | `async` (inchangé) |

Le tableau de comportement, qui montre que `async` et `parks` sont **deux choses** :

| Fonction | Suspend sa coroutine | Parque sa pile |
|---|---|---|
| `async fn` contenant des `await` | oui, à chaque `await` | non (E0767 interdit tout parquage direct) |
| `fn` synchrone contenant `await h` | non | oui (un `await` sur une fonction sync pompe la boucle depuis la pile native) |
| `fn` synchrone contenant `lock()` ou `Thread.join` | non | oui |
| `fn` synchrone contenant `synchronized (c) { … }` | non | oui (attente du moniteur) |

« Suspend » est donc le mauvais mot pour le parquage : une `async fn` suspend sans parquer. C'est
la raison pour laquelle **`suspends` ou `blocking` sont refusés** (section 4, options D).

## 4. Options comparées

Chaque option est jugée sur le même cas : une bibliothèque (`pub`), un trait, une `async fn`, `main`
et `synchronized`. Le croquis complet est dans `snippet.axle`.

### Option A : statu quo, inférence seule, sans écriture

```axle
// rien dans l'en-tête
pub fn fetchAll(urls : ArrayList<string>) : ArrayList<string> ! NetFailure {
    for (url of urls) { let body = await fetchOne(url); /* ... */ }
    return out;
}
```

- **Bibliothèque** : le lecteur ne voit pas le parquage. Il le découvre par E0767 au site d'appel.
- **Trait** : insuffisant. Un appel par trait ne voit pas le corps de l'implémenteur ; sans déclaration,
  le compilateur ne sait pas ce que la méthode peut parquer.
- **extern** : insuffisant. Le corps est du C, le compilateur n'a rien à dériver.
- **async fn** : identique, E0767 sur l'appel parquant.
- **synchronized** : identique, le parquage reste invisible.
- **Appel** : non marqué.
- **Migration** : zéro.
- **Verdict** : correct pour le même programme, insuffisant aux frontières invisibles. C'est la base
  de toutes les autres options : l'inférence reste le moteur, la déclaration ne sert qu'aux frontières.

### Option B : annotation `@wait(parks)` rendue écrivable aux frontières

```axle
@wait(parks)
pub fn fetchAll(urls : ArrayList<string>) : ArrayList<string> ! NetFailure { ... }

trait Upstream {
    @wait(parks)
    fn query(self, statement : string) : string ! HttpFailure;
}
```

- **Bibliothèque** : la claim est une ligne au-dessus de la signature. Le lecteur la voit, sans la
  voir dans l'en-tête.
- **Trait** : même règle que pour l'option C.
- **extern** : déjà honoré par membre dans le stdlib (documenté dans `codes/concurrency.md`).
- **async fn** : refusé à l'écriture (E0767 sur le parquage direct).
- **synchronized** : identique.
- **Appel** : non marqué.
- **Migration** : zéro pour le stdlib (`@wait(parks)` y est déjà, sept occurrences dans
  `concurrent.axle` et d'autres dans `process.axle`). Pour les programmes, seule la règle de
  frontière est nouvelle.
- **Inconvénients** : `wait` est un mot interne, pas un nom de la langue. R3 demande une grammaire
  `@nom(clé: valeur)` et une catégorie par annotation ; `@wait` relève de la catégorie **Contrat**,
  donc il tient dans R3. Mais il sort de la ligne de la signature, ce qui est exactement le reproche
  fait à `!`, en moins visible.
- **Verdict** : acceptable, et c'est l'option de repli si le langage refuse un mot nouveau. Je ne la
  recommande pas : le nom est interne, et le lecteur voit mieux un mot à côté de `pub` et `async`.

### Option C : modificateur `parks` dans l'en-tête (recommandée)

```axle
pub parks fn fetchAll(urls : ArrayList<string>) : ArrayList<string> ! NetFailure { ... }

trait Upstream {
    parks fn query(self, statement : string) : string ! HttpFailure;
}

extern "C" from "axle_weights" {
    parks fn fetchWeightsBlob(url : string) : string ! IoError;
}
```

- **Bibliothèque** : `pub parks fn` se lit comme `pub static async fn`. Le modificateur décrit ce que
  la fonction EST, `!` ce qu'elle peut lever, le type de retour ce qu'elle rend.
- **Trait** : la déclaration est le plafond. Un implémenteur peut parquer **moins** que le trait, jamais plus.
- **extern** : affirmation non vérifiable, prise sur parole comme `@link`. Sans `parks`, le C est
  supposé ne pas toucher à l'attente de la tâche (il tient le porteur, documenté dans `async-io.md`).
- **async fn** : `async parks fn` est refusé. Une coroutine ne parque pas sa pile.
- **synchronized** : entrer dans `synchronized` est un parquage ; une fonction pub qui le fait écrit `parks`.
- **Appel** : non marqué. Le mode se marque au site (`spawn`, `await`, `detach`), le parquage se lit
  sur la signature et se refuse au site par E0767.
- **Migration** : stdlib mécanique. Programmes : les `pub` qui parquent reçoivent une erreur tant qu'ils
  n'écrivent pas le mot ; le mot lui-même ne casse rien, puisqu'il n'existait pas.
- **Point ouvert** : `parks` reste un mot contextuel devant `fn`. Aucun compte de `pub` qui parquent
  dans `tests/samples/` n'a été fait : à mener avant de trancher.
- **Métadonnées** : `HirFunction::wait` existe déjà ; si le champ ne change pas, pas de bump de schéma (à vérifier).
- **Verdict** : recommandé.

### Option D : mot `suspends` ou `blocking`

```axle
pub suspends fn fetchAll(...) : ... ! NetFailure { ... }
pub blocking fn fetchAll(...) : ... ! NetFailure { ... }
```

- **Rejeté pour `suspends`** : une `async fn` suspend, et c'est la confusion que cette
  séparation doit supprimer. Le même mot désignerait une coroutine qui ne parque pas et une fonction
  qui parque. Un lecteur tiendrait `async fn` pour un `suspends`, ce qu'elle n'est pas.
- **Rejeté pour `blocking`** : la doc publique l'emploie déjà pour un appel qui tient le porteur
  (`async-io.md`). Le mot a deux sens dans le dépôt.
- Le reste est identique à l'option C ; le choix ne porte que sur le mot.

### Option E : marqueur dans le type de retour

```axle
fn fetchAll(urls : ArrayList<string>) : ArrayList<string> parks ! NetFailure { ... }
```

- **Rejeté.** Le type de retour dit ce qui est rendu. Le mettre à `parks` mélange une valeur et un effet
  dans la même case, et `failure-transport.md` L96-112 exclut déjà les effets des types de fonction.
- Un marqueur de retour ne peut pas non plus servir `main` et les lambdas : une valeur de fonction
  n'a pas de case où le porter (voir la règle sur les valeurs de fonction).
- Le langage a déjà choisi le retour pour la suspension : `async fn f() : T` rend `Future<T>`. C'est
  un choix de **valeur** (le handle que l'appelant doit consommer), pas un effet ; l'étendre au
  parquage superposerait deux choses qui ne sont pas du même ordre.

### Option F : inférence totale, vérification seule, aucun mot

Même chose que l'option A, avec une garde : le compilateur refuse un appel parquant depuis un contexte
qui ne le peut pas. Cela existe déjà pour les `async fn`.

- **Suffisant dans un programme**, où le corps de tout appelé est visible par la fixpoint.
- **Insuffisant** pour `extern` (corps en C) et méthode de trait (l'appel ne voit pas l'implémenteur).
- **Verdict** : bon moteur, pas une syntaxe. C'est le fond de l'option C : inférence **dedans**,
  déclaration **aux frontières**.

### Option G : la proposition de la synthèse, `! IoError, parks`

- **Rejetée** : elle mélange deux axes, et `parks` n'est pas un type, donc la liste `IoError, parks` n'est pas valide.

## 5. La recommandation, règle par règle

**Frontières** : une fonction est une frontière si son corps est invisible au compilateur :
- `pub` (si la fonction parque : `parks` obligatoire ; si elle ne parque pas : `parks` interdit) ;
- `extern` (`parks` écrit = affirmation prise sur parole ; absent = ne parque pas) ;
- méthode de trait sans corps (le trait est le plafond) ;
- valeur de fonction : pas d'effet dans le type, statu quo (les appels par valeur sont refusés
  en `async` par E0767, comme aujourd'hui).

**Intérieur d'un module** : `parks` n'est jamais requis. S'il est écrit, il est vérifié comme aux
frontières (même règle de double sens), ce qui évite une claim morte.

**Frontière `pub` vérifiée dans les deux sens** : un `pub` qui parque sans le mot est refusé (le
lecteur ne voit pas le parquage) ; un mot sur une fonction qui ne parque pas est refusé (le lecteur
verrait un parquage qui n'existe pas). Une claim vraie partout, pas une claim que personne ne contrôle.
C'est la règle de `CLAUDE.md` §7 (« a claim nobody has to make is a claim nobody checks ») appliquée
à la signature.

**Trait** : une implémentation peut parquer **moins** que le trait, jamais **plus**. C'est la même
règle de sous-ensemble que celle qui doit régir `!` (à écrire pour `!`, elle n'est pas documentée).
Pourquoi cette direction : un appelant par trait suppose le pire déclaré ; une implémentation qui
parque **moins** ne casse aucune garantie ; une qui parque **plus** casserait le contrat d'une
`async fn` qui s'appuie sur le trait.

**`async fn`** : jamais de `parks`. Une `async fn` ne parque pas sa pile ; une `async fn` qui appelle
un parquant reçoit E0767. `async parks fn` est refusé à l'en-tête.

**`main`** : pas une frontière, pas de `parks` à écrire. Il parque s'il `await`e ou entre dans
`synchronized`, et c'est dérivé.

**Appel** : non marqué pour le parquage. Le mode de démarrage se marque au site (`spawn`, `await`,
`detach`, voir R5). Une fonction parquante se refuse au site d'une `async fn` (E0767) et se résout
par `spawn`, ce qui est déjà le message du compilateur.

**Extern** : `parks` est une affirmation non vérifiable, honorée comme `@link` ; l'absence ne veut
pas dire « sûr », mais « ne touche pas l'attente de la tâche » (le C tient le porteur, documenté).

## 6. `synchronized` : la position révisée

La synthèse (Q6) demande un refus dédié pour tenir un moniteur pendant une attente. **Je change de
position**, pour une raison de décidabilité.

- Entrer dans `synchronized` **parque** déjà (seed du compilateur). Donc une fonction `pub` qui
  verrouille écrit `parks`, ce qui est une conséquence nouvelle à annoncer.
- `await` ou `receive()` **à l'intérieur** d'un `synchronized` en fonction sync : le danger d'interblocage
  dépend de savoir si la tâche attendue a besoin du même moniteur. Ce n'est pas décidable
  statiquement. Refuser rejetterait des programmes valides (un producteur qui attend un canal
  qu'un autre remplit sans toucher au verrou).
- **Règle retenue** : en `async fn`, le refus existant reste (E0722 pour `await`, E0767 pour l'entrée
  de `synchronized`). En sync, l'attente sous moniteur est **acceptée** et reçoit un reçu
  (`axle check --receipts` : « tient un moniteur pendant une attente », indice, pas une erreur).
- Pas de code nouveau pour Q6. Un refus en sync serait une décision explicite à part.

## 7. Q4, Q5, Q6 et R6 : nouveaux libellés

**R6 (nouveau libellé)** : « `parks` est un modificateur d'en-tête (comme `async`, `static`). Il est
écrit à la frontière (`pub`, `extern`, méthode de trait) quand la fonction parque, et vérifié dans
les deux sens ; il est inféré à l'intérieur d'un module. Il n'entre jamais dans `!`, ni dans le type
de retour. Une `async fn` ne l'écrit jamais. »

**Q4 (nouveau libellé)** : « `parks` s'écrit sur une fonction synchrone qui parque, à une frontière.
Une `async fn` ne l'écrit pas (`async parks fn` est refusé) : sa pile ne parque pas, seule sa
coroutine suspend. `main` n'écrit rien : il parque parce qu'il `await`e ou entre dans `synchronized`.
Une implémentation peut parquer moins que le trait, jamais plus. »

**Q5 (nouveau libellé)** : « Un alias de **liste d'exceptions**, et seulement cela :
`failures NetFailure = IoError, TimeoutError, ChannelDrained;`, utilisable dans `!`. L'alias ne contient
jamais `parks`, ne change pas le `catch` (qui nomme toujours un type), et ne règle que la longueur.
Le parquage s'écrit à part, dans l'en-tête. » Précision : c'est une nouveauté (pas d'alias de type
dans la doc publique) ; elle se livre seule, après R6.

**Q6 (nouveau libellé)** : « Entrer dans `synchronized` parque la fonction (elle écrit `parks` si
elle est une frontière). Une attente sous moniteur est refusée dans une `async fn` (E0722, E0767,
existants) et acceptée en sync, où elle est signalée par `--receipts`. »

## 8. Migration et coût

| Élément | Coût | Remarque |
|---|---|---|
| Stdlib : `@wait(parks)` vers `parks` | mécanique, petit | `concurrent.axle` (sept occurrences vues), `process.axle` et autres à compter |
| Parser : modificateur contextuel devant `fn` | petit | règle de `axle-guide-frontend` : mot contextuel, pas réservé |
| Nouvelles diagnostics (pub qui parque sans mot, mot en trop, `async parks`, `parks` sur corps de trait) | moyen | à minter ; un code par cause (R14) |
| Programmes existants : `pub` qui parque | à compter | le mot n'existait pas, donc la migration est une ajout, pas un changement de sens |
| Métadonnées stdlib | à vérifier | si `HirFunction::wait` est inchangé, pas de bump de schéma |
| Scratchpads `syntax-dx/scratchpads/` | à réécrire | ils écrivent `async fn … ! …, parks` (voir section 9) |

Le coût réel dépend d'un décompte qui n'a pas été fait ici : combien de `pub` parquent dans `tests/samples/`
et dans `examples/`. Je ne donne pas de chiffre.

## 9. Incohérences de SYNTHESE.md (et des scratchpads) repérées au passage

1. **Les scratchpads contredisent Q4.** `02_analyse_logs_parallele.axle` L336 (`async fn fetchWeights … ! IoError, parks`) et
   `07_serveur_http_async.axle` L476, L553, L581, L603, L1011 (`async fn … ! …, parks`) écrivent `parks`
   sur des `async fn`, alors que Q4 dit qu'une `async fn` ne parque pas. Le `parks` y est redondant ou faux.
2. **`@wait` et `parks` sont présentés comme vocabulaire utilisateur.** R3 classe « `@wait` silencieux »
   parmi les annotations à classer. Or `@wait` est réservé au stdlib : un programme qui l'écrit reçoit
   E0011 (`tests/samples/compile_fail/annotations/a_program_cannot_declare_a_wait.axle`). Et `parks` n'est
   pas un token : écrit dans `! … , parks`, c'est un nom de type.
3. **`never` est traité comme existant.** R6 et Q14 s'appuient sur un type de sortie `never`. La doc
   publique dit l'inverse : le langage n'a pas de type `Never` divergent (`panicMsg` est `: void`,
   `error-handling.md` L851). `never` est une fonctionnalité à livrer, pas un vocabulaire déjà présent.
4. Bonus, à trancher : R5 retire `.join()` et `Thread::run`/`create`, alors que la doc publique classe
   « a `Thread` join » parmi les attentes (`async-io.md` L136) et que la décision d'architecture garde
   `Thread` comme second handle. La synthèse le signale comme conflit, mais R5 tranche déjà dans le
   mauvais sens.

## 10. Points à vérifier avant de livrer

- Le comportement exact du parseur sur `! IoError, parks` (nom de type inconnu, code d'erreur exact).
- L'existence et le nom de l'erreur d'un `pub` qui parque sans mot : aucun code n'est encore minté ici.
- La règle de sous-ensemble des implémentations de trait pour `!` (non documentée : à écrire en même temps).
- Le décompte des `pub` qui parquent dans `tests/samples/`, `examples/` et `crates/*/axle_stdlib/`.
- Noms de stdlib du croquis (`ArrayList.add`, `Shared<T>.lease`, `BoundedChannel.receive`) : à vérifier.

## 11. Sources principales

`syntax-dx/SYNTHESE.md` ; `docs/internal/errors/codes/concurrency.md` ; `docs/internal/errors/failure-transport.md` ;
`docs/public/concurrency/async-io.md` ; `docs/public/errors/error-handling.md` ;
`crates/2-sema/axle_sema_facts/src/call/suspending/derive.rs` ; `crates/0-base/axle_ast/src/declaration/annotation.rs`.
