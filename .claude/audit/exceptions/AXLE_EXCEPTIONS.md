# Axle — Modèle d'erreurs : la spec complète

> Le document de référence pour la gestion d'erreurs d'Axle. Couvre la philosophie, **l'analyse de viabilité du `!`** (la question directe : *« c'est viable, le `!` ? »*), la syntaxe finale, les règles de désambiguïsation parser, le lowering (et pourquoi le runtime ne bouge pas), checked/unchecked, la hiérarchie, l'état réel câblé, et le plan de migration.
>
> **Position du document** : il **supersède** la partie « exceptions » du doc principal (`AXLE_SYNTAXE_FINALE.md` §3.1, §6.3‑6.4) **si** le modèle `!`/`?` est retenu. C'est l'objet de §2 (viabilité) de t'aider à trancher.

---

# 1. Ce qu'on veut garder (et pourquoi c'est juste)

Tes deux exigences sont le cahier des charges, non négociables :

1. **Visibilité** — l'ensemble des erreurs qu'une fonction peut produire doit être **lisible dans sa signature**.
2. **Non‑silence** — un appel faillible doit **forcer** une action : propager ou traiter. Jamais d'erreur avalée.

Ces deux propriétés sont exactement ce que les *checked exceptions* de Java apportent — et exactement ce que le `Result<T, E>` de Rust apporte aussi, par un autre chemin. Le débat « exceptions vs Result » n'est donc **pas** un débat sur ces garanties (les deux les donnent). C'est un débat sur **l'orthographe** et **sur qui écrit la propagation**.

Ton malaise ne porte pas sur la sémantique. Il porte sur la **clause `throws E1, E2` boulonnée après le type de retour**, qui sent le Java au milieu d'un langage à l'ADN TS/Rust.

---

# 2. **Le `!`, c'est viable ?** — analyse franche

Réponse courte : **oui, et c'est même l'option au plus faible risque** — mais ce n'est pas la seule, et elle a de vraies faiblesses. Voici l'analyse complète pour que tu tranches en connaissance de cause.

## 2.1 L'argument décisif : Axle a DÉJÀ un Result, sous le capot

Le modèle d'exceptions d'Axle **n'est pas** du déroulement de pile C++. C'est un **MVP par polling** : après chaque appel d'une fonction qui peut lever, codegen émet

```llvm
%has = call i1 @axle_has_exception()
br i1 %has, label %dispatch, label %continue
```

C'est **mot pour mot l'ABI d'un `Result<T, E>`** : un retour normal, puis un test du tag d'erreur. La machine à exceptions d'Axle **est** une machine à `Result`. Donc choisir `!`/`?` ne crée **rien de nouveau côté runtime** — c'est une **ré‑orthographe de surface** d'une mécanique déjà là. Ça, c'est l'argument qui rend `!` viable à bas risque : **le binaire ne change pas.**

## 2.2 Faisabilité parser (le point technique réel)

Le `!` est déjà un token (NOT logique `!x`, `!=`, `!is`). Question : `fn f() : string ! IOException` est‑il parseable sans ambiguïté ?

**Oui.** Après `) :`, le parser est en **position de type**. Il lit le type de retour (`string`), puis voit `!`. Or `!` n'a **aucun usage en position de type** aujourd'hui — il n'y est jamais un opérateur. Donc en position de type, `!` est sans ambiguïté l'ouverture de l'ensemble d'erreur. En **position d'expression** (`return !x;`), c'est le NOT — contexte différent, zéro collision. Vérifs de bord :

| Cas | Lecture | Verdict |
|---|---|---|
| `fn f() : string ! IOException` | type `string`, puis erreur `IOException` | ✅ |
| `fn f() : User? ! NotFound` | nullable `User?`, puis erreur `NotFound` | ✅ (suffixe `?` consommé avant `!`) |
| `fn f() : Map<K,V> ! Error` | générique fermé, puis `!` | ✅ |
| `fn f() : bool { return !done; }` | `!` en position d'expression = NOT | ✅ (contexte distinct) |
| `f() ! g()` au milieu d'une expr | n'existe pas — `!` infix n'est pas un opérateur d'expression | ✅ (pas d'ajout) |

Le `?` de propagation (`expr?`) se distingue lui aussi : du **ternaire** (`? … :` a un `:` plus loin), du **suffixe nullable** (en position de *type*, pas d'expression), et du **`?.`** (suivi de `.`). Rust et Swift vivent exactement avec cette cohabitation. **Coût parser : modéré, pas bloquant.**

## 2.3 Les vraies faiblesses du `!` (à assumer)

1. **Sigil non‑standard dans cette position.** Aucun langage mainstream n'écrit l'union d'erreur en **infixe** `R ! E1, E2`. Zig écrit `!T` (préfixe) ou `E!T`. Swift met `throws` (mot). Rust met `Result<T,E>`. Donc `R ! E` est **idiomatiquement neuf** — un dev qui arrive ne le devine pas, il l'apprend. C'est la faiblesse principale.
2. **Lecture « NOT » parasite.** `string ! IOException` peut, au scan rapide, évoquer « string *pas* IOException ». Une fois la règle connue (« `R ! E` = renvoie R, ou échoue avec E »), ça passe — mais le premier contact surprend.
3. **La liste `, `** d'erreurs (`R ! A, B, C`) ajoute une virgule en fin de signature ; sans danger (la liste se termine au `{`/`;`) mais visuellement chargée au‑delà de 2‑3 types. Mitigation : encourager un **type somme d'erreur** par domaine (`! AppError`) plutôt que de longues listes.

## 2.4 Les deux alternatives, comparées sans complaisance

| Option | Familiarité | Visibilité | Non‑silence | Coût implémentation | Risque runtime | Verdict |
|---|---|---|---|---|---|---|
| **`R ! E` + `?`** (recommandé) | moyenne (sigil neuf) | ✅ dans le type | ✅ `?`/`catch` obligatoire | **faible** (re‑skin parser/sema) | **nul** (runtime inchangé) | **le meilleur compromis prod** |
| **`Result<T, E>` explicite** (Rust pur) | **haute** | ✅ dans le type | ✅ `?`/`match` | **élevé** (vrai type somme `Ok`/`Err`, `match` exhaustif, `?` desugar) | **élevé** (2ᵉ système d'erreur *par valeur* en plus du système exception existant, sauf migration totale) | familier mais lourd, fragmente le modèle |
| **garder `throws`** (statu quo) | haute (Java) | ✅ après le retour | ✅ | **nul** (déjà là) | nul | marche, mais c'est l'esthétique que tu rejettes |

### Pourquoi pas `Result<T,E>` malgré la familiarité ?

C'est tentant (« j'aime bien le Result à la Rust ») mais il y a un piège architectural. Le runtime d'Axle est **exception‑based** (slot thread‑local, hiérarchie de classes, dispatch `subclass_closure`, `try/catch`). Adopter `Result<T,E>` comme **surface** te laisse deux issues, toutes deux coûteuses :

- **(a) `Result` = sucre sur la machine exception.** `Ok`/`Err` ne sont pas de vraies variantes ; tu ne peux pas stocker/passer un `Result` comme valeur de première classe proprement → abstraction qui fuit.
- **(b) `Result` = vrai type somme par valeur.** Tu construis un *second* sous‑système d'erreur (propagation par retour de valeur) **à côté** du système exception déjà implémenté → deux mécaniques d'erreur en parallèle, ou une réécriture complète du runtime. Chantier de plusieurs mois, gros risque.

Le `!` évite ce piège **parce qu'il est honnête** : il ne prétend pas être un type valeur, il **est** l'exception machinery, juste mieux orthographiée. `R ! E` = « renvoie R par le chemin normal, ou délivre un E par le chemin de throw existant ». `?` = « si le slot d'exception est armé, retourne tôt ». `catch` = « teste le slot ». Mapping 1:1 avec ce qui tourne déjà.

## 2.5 Verdict

> **Prends `!`/`?`.** C'est viable, c'est le seul chemin qui te donne le *feel* Result **sans toucher au runtime**, donc le bon choix pour une mise en prod. Accepte sa faiblesse (sigil neuf) ; elle se paie en *une ligne de doc* (« `R ! E` = renvoie R, ou échoue avec E »), pas en risque d'ingénierie.
>
> Si un jour tu veux le `Result<T,E>` **valeur de première classe** (le stocker, le mapper, `match` dessus), ce sera une *évolution additive* au‑dessus du `!` — pas un prérequis. Ne bloque pas la 1.0 dessus.

Le reste du document spécifie le modèle `!`/`?`.

---

# 3. Le cadeau qui réconcilie : **Option = `T?`, Result = `T ! E`**

Le point qui devrait clore le débat « j'aime bien Rust mais bon » :

| Affordance Rust | Équivalent Axle 1.0 | Déjà dans la grammaire ? |
|---|---|---|
| `Option<T>` (présence) | **`T?`** + narrowing flow‑sensible | ✅ figé |
| `Result<T, E>` (faillibilité) | **`T ! E1, E2`** (union d'erreur en retour) | 🔧 re‑skin de `throws` |
| `?` propagation | **`expr?`** | 🔧 à câbler (postfixe) |
| `match` sur `Err` | **`expr catch e { … }`** + `try/catch` bloc | ✅ machinerie présente |
| `panic!` | **`panic`** (bugs, abort) | ✅ présent |

Tu n'importes pas les enums de Rust : Axle a **les deux mêmes affordances**, orthographiées pour sa grammaire. `T?` = « peut être absent », `T ! E` = « peut échouer », `?` = « fais remonter ».

---

# 4. Syntaxe finale

## 4.1 Déclarer ce qu'une fonction peut rater — l'union d'erreur

```axle
// Infaillible — pas de `!`, signature nette.
fn double(x : i32) : i32 { return x * 2; }

// Faillible — l'ensemble d'erreur fait partie du type de retour.
fn read(path : string) : string ! IOException { … }

// Plusieurs erreurs possibles.
fn parse(src : string) : Config ! IOException, ParseException { … }
```

**Lecture** : `: string ! IOException` = « renvoie `string`, **ou** échoue avec `IOException` ». L'info « ce que ça peut rater » est **dans le type**, pas dans une clause à part.

## 4.2 Propager — `?`

```axle
fn load(p : string) : Config ! IOException, ParseException {
    let raw : string = read(p)?;     // si read échoue → load échoue avec la MÊME erreur
    return parse(raw)?;              // idem
}
```

- **`expr?`** : si `expr` échoue, la fonction courante retourne tôt en propageant l'erreur.
- **Légal seulement si l'erreur de `expr` ∈ l'ensemble `!` de la fonction englobante** (ou est attrapée). Sinon **`E0005`** — c'est la garantie « visibilité » rendue mécanique : tu **ne peux pas** propager une erreur que ta propre signature ne déclare pas.

## 4.3 Traiter sur place — `catch` en position d'expression

```axle
fn loadOrDefault(p : string) : Config {     // infaillible : elle gère tout
    let raw : string = read(p) catch e {
        Console.println("read failed: " + e.message);
        return defaultConfig();              // sortir…
    };
    return parse(raw) catch _ {
        defaultConfig()                       // …ou fournir une valeur de repli
    };
}
```

- **`expr catch binding { … }`** : le bloc doit soit **fournir une valeur** du type attendu, soit **sortir** (`return` / `throw`).
- **Impossible d'ignorer** : un appel faillible dont le résultat est **utilisé** sans `?` ni `catch` est **rejeté (E0005)**. C'est la garantie « non‑silence ».
- `catch _` ignore le binding (mais pas l'erreur — tu fournis quand même une valeur ou tu sors).

## 4.4 Traiter plusieurs instructions — le `try/catch/finally` bloc (conservé)

La forme expression `catch` couvre **un** appel. Pour entourer **plusieurs** instructions, le statement `try/catch/finally` reste la forme canonique :

```axle
try {
    let a : string = read(p1)?;          // `?` ici propage vers le `catch` englobant
    let b : string = read(p2)?;
    use(a, b);
} catch e : FileNotFoundException {
    recover();
} catch e : IOException | ParseException {   // multi-catch ; e typé à la base commune
    log(e.message);
} finally {
    cleanup();                                // toujours exécuté
}
```

**Règles figées :**
- **Binding name‑first** : `catch e : Type` (jamais le C‑style `catch (Type e)`). Cohérent avec `let x : T`.
- **Multi‑catch** : `catch e : A | B` — `e` typé à la base commune.
- **Catch sous‑type CÂBLÉ** : `catch e : Base` attrape `Base` **et toute sous‑classe transitive** (via `subclass_closure` + compare d'`i32`). Donc `catch e : Exception` attrape tout, `catch e : IOException` attrape `FileNotFoundException`/`EOFException`.
- **`finally`** : optionnel ; `try { } finally { }` sans `catch` est valide. Sémantiques épinglées : un `return` dans le `try` calcule sa valeur **avant** le `finally` ; `finally` imbriqués en LIFO ; un `finally` non‑lançant préserve l'exception en vol pour le handler suivant.

## 4.5 Lever — `throw`, sans `new`

```axle
throw NotFound(path);          // construit + lève (PAS `throw new NotFound(path)`)
throw e;                       // relève une valeur existante
```

- `throw new X()` est **rejeté (E0001)** — en position de throw, un appel sur un type d'exception construit **et** lève.
- Un `throw` d'un type **checked** doit figurer dans l'ensemble `!` de la fonction **ou** être attrapé (sinon `E0005`). La famille `RuntimeException` est unchecked (voir §5).

## 4.6 Déclarer un type d'exception

Grammaire identique à une classe (champs, `constructor`, méthodes). `extends Exception` est implicite (donc `message : string` hérité) ; un `extends` explicite cible une autre exception.

```axle
exception NotFound {
    path : string;                              // champ propre ; `message` hérité (héritage de champs d'exception CÂBLÉ)
    constructor(path : string) {
        super("not found: " + path);            // forwarde le message à Exception
        this.path = path;
    }
}

exception BadInput extends RuntimeException {    // sous‑classe une autre exception (ici : unchecked)
    constructor(message : string) { super(message); }
}

exception Timeout {
    ms : i64;
    constructor(message : string, ms : i64) {
        super(message);
        this.ms = ms;
    }
    fn seconds() : i64 { return this.ms / 1000; }
}
```

- Une `class` ordinaire ne peut **pas** étendre `Exception` (sema rejette, pointe vers la forme `exception`).
- **Champs `;`‑séparés** (règle OOP générale du doc principal).

---

# 5. Checked vs unchecked — la règle qui rend tout net

La hiérarchie existante se mappe parfaitement sur le modèle `!`/`panic` :

```
Throwable
├── Error                                  (irrécupérable, hors modèle utilisateur)
└── Exception
    ├── RuntimeException                    ← UNCHECKED (= bugs, façon panic)
    │   ├── IllegalArgumentException
    │   ├── IllegalStateException
    │   ├── NullPointerException
    │   ├── IndexOutOfBoundsException
    │   ├── ArithmeticException
    │   ├── ClassCastException
    │   ├── UnsupportedOperationException
    │   ├── NoSuchElementException
    │   └── ConcurrentModificationException
    ├── IOException                         ← CHECKED (= erreurs attendues)
    │   ├── FileNotFoundException
    │   ├── EOFException
    │   ├── SocketException
    │   ├── ConnectException
    │   └── HttpException
    ├── ParseException                      ← CHECKED
    ├── InterruptedException                ← CHECKED
    └── TimeoutException                    ← CHECKED
```

| Catégorie | Dans le `!` ? | `?`/`catch` requis ? | Analogue Rust |
|---|---|---|---|
| **Unchecked** (`RuntimeException` & descendants) | **interdit** dans le `!` | non — propage/abort automatiquement | `panic!` |
| **Checked** (le reste : `IOException`, `ParseException`…) | **obligatoire** dans le `!` si laissé remonter | **oui** | `Result` |

```axle
fn divide(a : i32, b : i32) : i32 {
    return a / b;        // peut lever ArithmeticException (UNCHECKED) → PAS dans la signature, pas de `?`
}

fn readConfig(p : string) : Config ! IOException {   // IOException CHECKED → DANS le `!`
    let raw : string = readFile(p)?;                 // `?` obligatoire sur l'appel checked
    return parse(raw);
}
```

> C'est exactement le partage de Rust : `Result` (erreurs attendues, dans le type, `?` au site d'appel) vs `panic!` (bugs, hors signature, automatique). La cérémonie est **proportionnée** : tu n'annotes que les erreurs *attendues*, jamais les panics.

---

# 6. Lowering — pourquoi le runtime ne bouge pas

C'est le point fort de l'option `!`. Tout se ramène à la machine de polling existante (`hir_codegen/exceptions/`).

| Surface | HIR | Codegen | Runtime touché ? |
|---|---|---|---|
| `fn f() : R ! E` | `may_throw=true` + ensemble d'erreur stampé (remplace l'info `throws`) | attribut `nounwind` retiré, poll après les appels | **non** |
| `expr?` | `HirExprKind::TryPropagate(expr)` | le `axle_has_exception()` + branche vers l'épilogue (propagation) — déjà émis | **non** |
| `expr catch e { … }` | `HirExprKind::CatchExpr { body, binding, handler }` | la dispatch‑chain existante, en position de valeur | **non** |
| `try/catch/finally` | inchangé | inchangé | **non** |
| `throw X(args)` | `HirThrowStmt { value, thrown_class }` | `__axle_throw` / slot thread‑local — inchangé | **non** |

Les symboles runtime restent : `__axle_throw`, `axle_has_exception`, `axle_take_exception`, `axle_current_exception_class_id`, `axle_register_exception_class`, `axle_unhandled_exception`. **Aucun nouveau symbole, aucun changement d'ABI.** Le travail est **100 % parser + sema + sweep**, ce qui est exactement ce qu'on veut pour un changement à bas risque en prod.

> Détail sema : l'effet `may_throw` (analyse `effects.md`) se calcule désormais depuis **l'ensemble `!` du retour** au lieu de la clause `throws`. Le `subclass_closure` (catch sous‑type) et l'enregistrement des classes au prologue de `main` ne changent pas.

---

# 7. État réel câblé (à ne pas re‑documenter comme limites)

Vérifié dans le code courant (`std/lang`, `codegen/lowering/exceptions.md`) :

- ✅ **Catch sous‑type** : `catch e : Exception` attrape une `IOException` lancée. (L'ancienne note « catch exact seulement » est **obsolète**.)
- ✅ **Héritage de champs d'exception** : une exception hérite et **prepend** les champs de sa base (`message` inclus). (L'ancienne note « field inheritance not wired » est **obsolète** *pour les exceptions* ; elle reste vraie pour les champs de **classe ordinaire**.)
- ⚠️ **Polling MVP, pas unwinding strict** : l'implémentation est un polling Windows‑MSVC‑compatible, pas du `invoke`/`landingpad` LLVM‑EH. Le **dispatch est correct** ; le passage au unwinding strict est une **optimisation** future (Q16), pas une correction.
- ⚠️ **Ctor d'exception dérivée** : un ctor `extends Exception` peut court‑circuiter le corps user — limite connue, à documenter.

---

# 8. Plan de migration `throws` → `!` (pour Claude Code)

1. **Parser — déclaration.** Après `) : Type`, accepter `! Type {"," Type}` comme **ensemble d'erreur du retour**. Garder `throws` comme **alias transitoire** le temps du sweep, puis le retirer du lexer/parser.
2. **Parser — propagation.** Postfixe `?` sur expression → `HirExprKind::TryPropagate(expr)`. Désambiguïser (cf. §2.2) : `?` postfixe vs ternaire (`:` suivant) vs suffixe nullable (position de type) vs `?.` (`.` suivant).
3. **Parser — catch expression.** `expr catch IDENT block` (et `catch _ block`) → `HirExprKind::CatchExpr { body, binding, handler }`.
4. **Sema — visibilité.** `may_throw` se dérive de l'ensemble `!`. `expr?` légal **ssi** chaque erreur checked de `expr` ∈ ensemble `!` englobant **ou** attrapée → sinon `E0005`. Un appel faillible **consommé** sans `?`/`catch` → `E0005`.
5. **Sema — checked/unchecked.** Checked = ne dérive pas de `RuntimeException` → autorisé/obligatoire dans `!`. Unchecked = `RuntimeException`+ → **interdit** dans `!` (diagnostic dédié) et n'exige jamais `?`.
6. **Codegen — zéro changement runtime.** `TryPropagate` = le poll+branche existant ; `CatchExpr` = la dispatch‑chain en position de valeur. (Cf. §6.)
7. **Sweep.** Stdlib `.axle` : `throws X` → `! X`. Samples idem. `docs/language.md` : réécrire la section Exceptions autour de `T ! E`, `?`, `catch`, en gardant `try/catch/finally` bloc. Retirer les caveats obsolètes (§7).
8. **Tests.** Ajouter `compile_pass` : `propagate_question.axle`, `catch_expr_default.axle`, `error_set_two.axle`. `compile_fail` : `propagate_undeclared_error.axle` (E0005), `unused_faillible_call.axle` (E0005), `unchecked_in_error_set.axle`.

---

# 9. Exemple complet — du `throw` au `catch`, en `!`/`?`

```axle
exception ConfigError extends ParseException {       // checked
    line : i32;
    constructor(message : string, line : i32) {
        super(message);
        this.line = line;
    }
}

// Faillible : déclare ses erreurs attendues dans le type de retour.
fn parseConfig(src : string) : Config ! ConfigError {
    if (src == "") {
        throw ConfigError("empty config", 0);        // pas de `new`
    }
    return buildConfig(src);
}

// Faillible : propage avec `?` (IOException et ConfigError DOIVENT être déclarés).
fn loadConfig(path : string) : Config ! IOException, ConfigError {
    let raw : string = readFile(path)?;              // propage IOException
    return parseConfig(raw)?;                         // propage ConfigError
}

// Infaillible : gère tout, donc pas de `!` dans sa signature.
fn loadConfigOrDefault(path : string) : Config {
    return loadConfig(path) catch e {
        Console.println("config load failed: " + e.message);
        defaultConfig()
    };
}

fn main() : i32 {
    let cfg : Config = loadConfigOrDefault("app.toml");
    // ... aucune erreur ne peut s'échapper d'ici : main est infaillible.
    return 0;
}
```

---

# 10. Codes d'erreur

| Code | Sens |
|---|---|
| **E0005** | erreur checked propagée sans figurer dans l'ensemble `!` englobant ; **ou** appel faillible consommé sans `?`/`catch` ; **ou** `throw` checked non déclaré/attrapé |
| **E0001** | `throw new X()` (le `new` est interdit en throw) ; `class` ordinaire qui étend `Exception` ; unchecked placé dans un ensemble `!` |
| (diag dédié) | `?` sur une valeur non‑faillible (l'expression ne peut pas échouer) → warning/hint |

---

# 11. TL;DR

- **Garde tes garanties** : visibilité (erreurs dans le type) + non‑silence (`?`/`catch` obligatoire).
- **`!` est viable et recommandé** : c'est une **ré‑orthographe de la machine exception existante**, donc **runtime inchangé** — le bon choix prod. Faiblesse unique : sigil neuf, payé en une ligne de doc.
- **Syntaxe** : `fn f() : R ! E1, E2` (déclare) · `expr?` (propage) · `expr catch e { … }` (traite) · `try/catch/finally` (bloc) · `throw X(args)` (lève, sans `new`).
- **`Option = T?`, `Result = T ! E`** — tu as le Result de Rust, écrit pour Axle, sans reconstruire le runtime.
- **Alternative** `Result<T,E>` valeur : plus familière mais beaucoup plus lourde (2ᵉ système d'erreur) — *évolution future possible, pas un prérequis 1.0*.

*Fin du document Exceptions.*
