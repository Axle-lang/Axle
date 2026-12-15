# Round 2, lot 06 : classes, constructeurs, exceptions, traits

> Périmètre : déclaration des classes (constructeur primaire, délégation, héritage),
> exceptions (`message`, `throw X(...)`), relations de type (`extends`, `implements`, `:`,
> `impl`, conformité structurelle, `dyn`, E0709). Aucun fichier du dépôt modifié.
> Syntaxe cible, non compilée : voir `snippet.axle` à côté de ce rapport.

## 0. Sources et limites

Lues : `syntax-dx/SYNTHESE.md` (R7, R8, Q8, Q9, Q16, Q18) ; `.claude/audit/decisions/`
(`surface-refusals-2026-11.md`, `2026-11-23-syntax-review-v0.23.md` D1-D14, §3.2, §3.3,
§3.13, §3.15) ; `tour.md` (L117-133, L1112-1205, L1384-1517) ; `generics-and-traits.md`
(L245-275, L610-649) ; `error-handling.md` (L160-270, L565-590) ;
`classes-and-structs.md`, `declarations.md` ; 14 samples de classes, oop et compile_fail ;
scratchpads 01, 03, 05 et le dossier 08.

Limites : chiffres par `git grep` et scripts par nom, pas une analyse de types. Non
vérifié : `X(args)` hors `throw` (§7), le message d'une exception sans `message =`,
le code d'erreur neuf (aucun numéro choisi, à minter dans `code.rs`).

## 1. Réponses aux questions

**Q9.** Un paramètre sans marque de champ n'est pas un champ. Il est visible dans les
initialiseurs de champ, dans `extends Base(args)` et dans le bloc `constructor { }`. Il
n'est pas visible dans les méthodes, ni via `self`. `! E` s'écrit après la liste de
paramètres, avant `extends`. La délégation est `this(...)`. Une exception lit ses
paramètres dans `message = "...${a}"`, et `super(message)` disparaît.

**Q8.** `new Box(42)` infère `Box<i32>` : `T` apparaît dans un paramètre (`pub value : T`).
`new Table(64)` ne peut pas inférer `K`, `V` depuis `pub capacity : i32` : il faut
l'annotation (`let t : Table<string, i32> = new Table(64);`) ou `new Table<string, i32>(64)`.

**Q18.** Pas de visibilité propre à un paramètre : la visibilité appartient au champ qu'il
crée (`pub(crate) store : Store` dans l'en-tête). `pub(crate) use` ne peut pas élargir ;
`pub use` ré-exporte à la visibilité écrite.

**Conformité structurelle.** Trois classes de la stdlib (`ArrayList`, `HashMap`, `HashSet`)
satisfont sans le dire 7 couples trait/classe. Les samples en comptent 14 dans 12 fichiers
(3 tests nommés `structural_*`). Détail en §6.

## 2. Règles

**C1. Marque de champ.** Un paramètre d'en-tête est un champ ssi il porte `pub`,
`pub(file)`, `pub(crate)`, `pub(derived)` ou `readonly` (seul ou combiné : `pub readonly id : i64`).
Sans marque, c'est un paramètre pur. `var` et `let` ne sont pas des marques (§3).

**C2. Portée d'un paramètre pur.** Visible dans les initialiseurs de champ
(`cached : Cache = cache;`), les arguments de `extends` et le bloc `constructor { }`.
Pas dans les méthodes : `self.cache` sans marque est une erreur, qui propose la marque.

**C3. Champ d'en-tête.** Visibilité et `readonly` suivent la règle existante
(`tour.md` L1112-1204). Un champ d'en-tête n'a pas d'initialiseur `= expr` ni de `static` :
sa valeur est le paramètre. Une valeur par défaut s'écrit en champ de corps.

**C4. Ordre d'initialisation.** (1) `extends Base(args)` et le constructeur du parent ;
(2) affectation des champs d'en-tête ; (3) initialiseurs, dans l'ordre de déclaration ;
(4) corps `constructor { }` ou corps du secondaire. Un secondaire `this(...)` exécute tout
ce qui précède via le primaire, puis son corps.

**C5. `! E` d'en-tête.** `class C(...) ! E`, après la liste, avant `extends`. Couvre les
initialiseurs, les arguments et le constructeur du parent, le corps `constructor { }`. Ne
s'écrit que si la classe a une liste `(...)`, même vide. Hors de `E`, la règle E0005 existante s'applique.

**C6. Forme primaire.** Une classe a une forme primaire si elle porte `(...)`. `constructor { }`
(sans liste) est son corps, au plus un, et seulement dans une telle classe. Une classe sans
`(...)` garde `constructor(...)` et `super(...)`, sans migration forcée.

**C7. Délégation.** Dans une classe primaire, chaque `constructor(...)` commence par
`this(args)` ; `super(...)` y est refusé (les arguments du parent vont dans `extends`).
`this(...)` se résout comme `new` (arité puis type, E0774 en cas d'élargissement). Un cycle est une erreur.

**C8. Héritage d'arguments.** `extends Base(args)` seulement dans une classe primaire.
`extends Base` seul = constructeur sans argument du parent (règle actuelle).

**C9. Exceptions.** `exception X(params) extends B(args) { ... }`. Pas de `!` d'en-tête,
pas de `implements` (E0609). `message = e;` est un initialiseur du champ hérité
`message` : une redéfinition dérivée l'emporte (sample `class_field_default_inherited_overwrite`).
`super(message)` n'a plus d'objet dans le cas courant.

**C10.** `exception X(pub message : string)` est refusé. Sans marque, `message : string`
reste possible : le champ est à gauche, le paramètre à droite.

**C11. Lancement.** `throw X(args)` seul. `throw new X(...)` est refusé (E0001, sample
`throw_new_rejected`). Raison : `new` annonce une construction que le programme garde et
peut stocker, rendre ou passer. Une exception n'est pas gardée : `throw` la remet au `catch`.
Le registre écrit « redondant », je le complète par cette raison. `X(args)` hors `throw` :
à refuser, non vérifié (§7).

**C12. Traits, un mot par relation.**
- `class`, `struct`, `enum` : `implements T1, T2` (mot à créer : aujourd'hui identifiant).
- `exception` : aucun trait (E0609).
- `trait T extends A, B` : super-traits, liste permise (pas de base de classe).
- `:` ne lie plus un type à un trait. Il garde : type, retour, paramètre, champ, borne
  `<T : A + B>`, étiquette de tuple.
- `enum E as u8 implements T` : `as` pour la représentation (déjà construit).

**C13. `impl Trait for Type { ... }`** : premier niveau seulement, pour un type déclaré hors
du crate (E0784 maintenu pour un type local ; E0800 pour un trait étranger). Le `impl` dans
un trait reste refusé.

**C14. Conformité nominale seule.** Un type satisfait un trait s'il le déclare ou s'il est
équipé par `impl`. Une correspondance de méthodes ne suffit plus ; E0601 reste la
borne non satisfaite. E0606 (défaut hérité sans déclaration) n'a plus de cas.

**C15. Champ de type trait : E0709 maintenu.** Sa cause est écrite dans
`error/msg/unsupported.rs` : un champ de type trait est lowered en pointeur d'objet, sans la
sémantique de possession. Alternative : `class Holder<T : Shape>`. Conflit avec D5 (§5).

**C16. `dyn` refusé** (sample `dyn_is_not_written`, PARSE). La règle « `dyn` obligatoire »
de D4 item 4 n'est pas retenue.

**C17. Défaut de paramètre refusé** (`class C(x : i32 = 0)`). Non implémenté
(`declarations.md` L289, L341). Les scratchpads 03 et 05 l'utilisent (§8).

## 3. Pourquoi `var` / `let` ne sont pas des marques de champ

La question proposait `pub`/`var`/`let`. Trois raisons l'écartent. D1 fait de `let`/`var`
des mots de liaison locale. `readonly` existe déjà pour un champ écrit une fois dans le
constructeur (`tour.md` L1151, L1162) : un `let` dirait la même chose sous un autre nom
(deux graphies pour une intention). `var` n'ajoute rien, les champs étant mutables par défaut.

Coût : un champ privé venu de l'en-tête s'écrit en champ de corps avec initialiseur
(`cached : Cache = cache;`), une ligne.

Alternative écartée (B) : tout paramètre d'en-tête est un champ privé sauf `pub`. C'est la
lecture des scratchpads 03 et 05. Elle stocke des valeurs qui ne servent qu'à un
initialiseur, et rend le stockage invisible. À trancher si tu la préfères.

## 4. EBNF (esquisse, syntaxe cible)

```ebnf
(* "[x]" optionnel, "{x}" répétition. *)
class_decl       = [ visibility ] "class" IDENT [ type_params ]
                   [ primary_list [ error_clause ] ]
                   [ "extends" base_ref ]
                   [ "implements" trait_ref { "," trait_ref } ]
                   "{" { class_member } "}" ;
primary_list     = "(" [ header_item { "," header_item } ] ")" ;
header_item      = header_field | header_param ;
header_field     = ( field_visibility [ "readonly" ] | "readonly" ) IDENT ":" type ;
header_param     = [ "own" ] IDENT ":" type ;              (* sans marque : pas un champ *)
field_visibility = "pub" [ "(" ( "file" | "crate" | "derived" ) ")" ] ;
error_clause     = "!" type_name { "," type_name } ;
base_ref         = type_name [ type_args ] [ "(" [ arg_list ] ")" ] ;  (* args : forme primaire seulement *)
trait_ref        = type_name [ type_args ] ;

class_member     = field_decl | method_decl | static_decl | drop_decl
                 | constructor_decl | primary_body ;
primary_body     = "constructor" block ;                    (* sans liste, au plus une *)
constructor_decl = "constructor" "(" [ params ] ")" [ error_clause ] block ;
field_decl       = [ field_visibility ] [ "readonly" ] IDENT ":" type [ "=" expr ] ";" ;
block            = "{" [ ctor_call ";" ] { stmt } "}" ;     (* ctor_call seulement en tête *)
ctor_call        = "this" "(" [ arg_list ] ")"             (* forme primaire *)
                 | "super" "(" [ arg_list ] ")" ;          (* classe sans primaire *)

exception_decl   = [ visibility ] "exception" IDENT
                   [ "(" [ header_item { "," header_item } ] ")" ]
                   [ "extends" base_ref ] "{" { exc_member } "}" ;
exc_member       = field_decl | "message" "=" expr ";" | constructor_decl | method_decl ;

struct_decl      = [ visibility ] "struct" IDENT [ type_params ]
                   [ "implements" trait_ref { "," trait_ref } ] "{" { member } "}" ;
enum_decl        = [ visibility ] "enum" IDENT [ "as" int_type ]
                   [ "implements" trait_ref { "," trait_ref } ] "{" { variant | method_decl } "}" ;
trait_decl       = [ visibility ] "trait" IDENT [ type_params ]
                   [ "extends" trait_ref { "," trait_ref } ] "{" { trait_method } "}" ;
impl_decl        = "impl" trait_ref "for" type "{" { method_decl } "}" ;
type_param       = IDENT [ ":" trait_ref { "+" trait_ref } ] ;   (* ":" = borne, seul lien nom-trait en ":" *)
```

## 5. Conflits avec le registre

| Point | Décision existante | Ce lot | Statut |
|---|---|---|---|
| `:` = implements | **§866** (`features.md:166`), construit | `:` = type seul (R7) | **Conflit** : réouverture écrite requise |
| `implements` mot-clé | **D3** partiel ; lexeur le garde identifiant (`keywords.rs:153-159`) | mot-clé | test à inverser |
| `enum : i8` / `@repr(i8)` | D3 veut `@repr` ; le code écrit `enum X as i32` (8 cas) | `as` | **Conflit** D3 / état construit ; `as` retenu |
| `dyn` obligatoire | **D4 item 4** ; **§498** marqueur ; sample refuse `dyn` | `dyn` refusé | **Conflit interne** à D4 ; sample retenu |
| Conformité structurelle | **D4 item 3** à retirer ; greffe `bounds.rs:126-161` | retirée (C14) | Accord |
| E0709 | **D5 item 6** « lift E0709 » | maintenu (C15) | **Conflit** avec D5 |
| `exception`, `new`, `throw new` | surface-refusals ; sample | maintenus | Accord |
| Primaire | **D7** (§907), non construit | C1-C8 | Accord |

## 6. Chiffrage

Méthode : `git grep -o` / `-c` sur `tests/samples/` (3 189 fichiers) et la stdlib (58).
Scripts dans `scratchpad/round2/06/` (`conf.py`, `conf2.py`, `ctor.py`).

| Mesure | Valeur | Note |
|---|---|---|
| `super(message)` | **43** dans `tests/samples` ; 80 dans le dépôt | SYNTHESE : 41 |
| `throw X(...)` | **249** | confirmé |
| `throw new` | 1 sample de rejet | |
| En-têtes `: Trait` (class/struct/enum/trait/exception) | **179** samples (151/14/6/7/1) ; **21** stdlib | codemod : base ou trait exige la résolution de noms |
| `trait X : Y` | 7 samples + 3 stdlib (`Channel`, `InputStream`, `OutputStream`) | → `extends` |
| Constructeurs, `compile_pass` | **1 336** (943 fichiers) ; 371 en `compile_fail` ; 39 stdlib | SYNTHESE 1 338 = `compile_pass` seul |
| Corps d'une instruction | **834** / 1 336 | SYNTHESE « au moins 155 » : sous-estimé |
| Corps `self.f = p;` seulement | **831** / 1 336 | candidats au primaire, non optionnels |
| Conformité structurelle, stdlib | **3** classes × **7** couples (Iterable×3, Collection, List, Set, Map) | heuristique par nom |
| Conformité structurelle, samples | **14** couples / **12** fichiers ; 3 `structural_*` | heuristique par fichier |
| Samples `for (x of …)` + collection stdlib | **33** fichiers | dépendent d'`Iterable` implicite |

Coût, par ordre : `:` → `implements` (200 en-têtes, mécanique une fois la classification
faite) ; `super(message)` (43, à la main) ; conformité nominale (3 lignes stdlib, 14
couples de samples, et les 33 `for-of` à garder verts). Le primaire est additif.

## 7. Non vérifié

- `let e = X(...)` hors `throw` : pas de sample trouvé qui l'exige ou le refuse.
- Message d'une exception sans `message =` : valeur réelle non relue. La
  recommandation « nom du type » est nouvelle.
- Initialiseur qui lit un autre champ : l'ordre suit `tour.md` L1162-1165, non testé.
- Le snippet n'est pas compilé. `implements` n'existe pas dans le lexeur actuel.

## 8. Scratchpads : contradictions avec C1 et C17

- **03, `MemoryLineSource(name : string, lines : string[])`** (L124-136) : `self.lines.length`
  sur un paramètre sans marque. Lecture B, opposée à C1.
- **03, `FileLineSource(reader : BufferedReader, path : string)`** (L103-116) : même cas,
  `self.reader`, `self.path`.
- **05, `ComponentStore<T>(items : HashMap<…> = new HashMap())`** (L314) : sans marque,
  lu par `self.items`, et avec `= default` (C17 : non implémenté).
- **05, `Pouch(pub potions : … = …)`** (L278) : `= default` sur un champ d'en-tête (refusé, C3).
- **01** (`JournalFile(pub path)`, `LedgerError … message = "…"`) : conforme.
- **08** (`taskr`) : pas de primaire, rien à contredire.

Les scratchpads 03 et 05 sont à corriger avant de servir de banc d'essai.

## 9. Plan de migration

Chaque étape démarre par un test rouge (CLAUDE.md §1 règle 10) et est livrable seule.

0. **Registre** (sans code) : réouvrir §866 ; acter `dyn` refusé (D4 item 4), E0709 maintenu
   (D5 item 6), `enum as` (D3) ; une entrée par C1 à C17 avec codes réservés.
1. **Docs** : `error-handling.md` L237 (« `:` supertype » contredit `extends`) ;
   `classes-and-structs.md` L10 (`class MyClass : Parent, Iface1, Iface2`) et L28 ;
   `generics-and-traits.md` L245-275 à réécrire à l'étape 5.
2. **`implements`** : inverser `keywords.rs:153-159` ; parseur sur `class`, `struct`,
   `enum` ; `: Trait` en en-tête reste accepté avec erreur qui propose `implements`.
3. **Primaire** : un `compile_pass` par C1 à C8, un `compile_fail` par cas de la liste
   d'erreurs (C5, C6, C7, C17) ; stamps
   d'en-tête et ordre C4 en sema ; `constructor(...)` reste valide.
4. **Exceptions** : test rouge sur `extends B(args)` et `message =` ; migration des 43
   `super(message)` ; `throw new` garde son rejet.
5. **Conformité nominale** : ajouter `implements` à `ArrayList`, `HashMap`, `HashSet` avant
   de retirer la greffe (`bounds.rs:126-161`) ; les 3 samples `structural_*` passent en
   `compile_fail` E0601 ou reçoivent `implements` ; les 33 `for-of` restent verts.
6. **Codemod** `:` → `implements` sur 200 en-têtes, avec résolution de noms (`axle fix`),
   seul dans son commit.
7. **Refus définitif** de `:` d'en-tête.

Les étapes 3 et 5 sont les plus coûteuses. L'étape 6 a le plus gros diff, logique simple.

## 10. Incohérences de SYNTHESE.md

1. **R7 cite « D2 du v0.23 » pour `extends`/`implements`.** Le registre réserve D2 à
   `mut` et E0792/E0793 ; `extends`/`implements`/`@repr` est D3 (`2026-11-23-syntax-review-v0.23.md`
   L1237, L1580).
2. **Q9 tranche « un paramètre sans pub/var/let n'est pas un champ », mais les scratchpads
   03 et 05 font l'inverse** (`self.reader`, `self.lines`, `self.items` sur paramètres
   sans marque), et 05 utilise `= default` sur un paramètre primaire, que `declarations.md`
   L341 dit non implémenté. SYNTHESE §7bis présente Q9 comme réglée ; les programmes ne le sont pas.
3. **Chiffres de R8 faux ou mal bornés.** `super(message)` : 43 dans `tests/samples`
   (SYNTHESE : 41). « Corps d'une ligne : au moins 155 » : 834 sur 1 336 constructeurs de
   `compile_pass`. Le « 1 338 » ne vaut que pour `compile_pass`, sans le dire.
