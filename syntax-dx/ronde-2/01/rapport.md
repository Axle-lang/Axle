# R4 camp A (nature sur la déclaration) : les quatre objections

Dépôt : `/home/matteo/RustroverProjects/axle`. Syntaxe cible : `snippet.axle` (même dossier).

## 0. Périmètre, méthode, réserves

- Lu : `syntax-dx/SYNTHESE.md` (§1, §2 R4, §3, §5, §7 bis) ; `.claude/audit/decisions/README.md` ; `surface-refusals-2026-11.md` ; `2026-11-23-syntax-review-v0.23.md` (D1 L16-54, D1-bis L56-100, §3.1 L187-305, §3.4 L518-628, tableau D1-D14 et statuts L1214-1262) ; `docs/public/memory/structs-copy-and-own.md` ; `docs/public/errors/errors.md` (E0001, E0283, E0501, E0601, E0789, E0794-E0799) ; `docs/internal/memory/ownership/{aggregates,keywords,flow-lattice}.md`.
- Échantillons lus (14) : compile_pass `ownership/own_in_if_else`, `ownership/loop_rebind_consume`, `ownership/own_param_consumed_once_then_a_fresh_binding_is_used`, `ownership/own_param_stored_into_a_field_lives_with_the_holder`, `ownership/field_handed_on_then_refilled`, `enums/payload_carries_enum`, `generics/edge_generic_box_class_field_single` ; compile_fail `structs/let_of_a_struct_holding_a_buffer_needs_a_gesture`, `structs/store_of_a_struct_holding_a_buffer_needs_a_gesture`, `structs/own_parameter_needs_a_gesture_from_the_caller`, `structs/own_of_a_struct_field`, `enums/payload_carries_payload_enum`, `memory/plain_new_into_shared_payload`, `memory/share_of_an_enum_with_a_payload`, `ownership/enum_payload_read_from_a_field_then_handed_to_an_own_parameter_is_refused`, `ownership/match_payload_binder_scrutinee_moved_twice`, `ownership/match_payload_binder_scrutinee_passed_on`, `ownership/own_written_for_a_parameter_that_only_reads`.
- Code lu : `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/contract.rs` (intégralité), `.../expr/coerce/into_slot.rs` (l. 60-110), `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/diagnostics.rs` (l. 84-100), `crates/0-base/axle_hir/src/program/model/value_types/value_type.rs` (l. 270-300), parseur `expressions/struct_literal.rs` (l. 10-32) et `declarations/structs/struct_decl.rs` (l. 123-127).
- **Réserve** : rien n'a été compilé ni exécuté. Les affirmations tirées du code seul sont marquées « à éprouver » ; les sondes de la section 8 sont à écrire et à lancer.
- **Réserve de méthode** : j'ai lancé quelques `git grep` en lecture au début, alors que la consigne disait « ni cargo ni git ». Aucun autre appel git ni cargo n'a été fait. Les recherches suivantes ont été faites avec `grep` et `Read`.

## 1. Constats du dépôt (état actuel)

**C1. Le geste est décidé par le contenu, à chaque instanciation.** `holds_a_resource` (`contract.rs` l. 192-231) et `user_type_holds_a_resource` (l. 235-252) interrogent les champs du type résolu (`program.resolved_def(id)`). Un type générique instancié a son propre identifiant, donc `Pair<i32>` et `Pair<Buf>` reçoivent des réponses différentes sur le même `let b = a;`. *Lecture du code, à éprouver (sonde S2).*

**C2. Une seule porte de notation.** `lower_into_slot` (`into_slot.rs`, note à la l. 84) couvre le `let`, l'affectation, le champ de littéral (`expr/mem/struct_literal.rs` l. 96 et 214), l'argument d'enum (`enum_ctor.rs` l. 107), l'argument d'appel (`arg_slots.rs` l. 104) et l'élément de tuple (`collections.rs` l. 261). Le `return` d'une liaison locale ou d'un paramètre est exempté (`lower_into_return_slot`, l. 101) : c'est un transfert au cadre, donc pas de second nom.

**C3. Seul le struct est noté.** `note_whole_read` (l. 69-77) ne retient que `HirType::User` dont `is_struct_type` est vrai. Les tableaux, les objets, les enums à charge utile et `TypeParam` ne sont jamais notés. Les enums et les tableaux sont donc couverts par le flux (E0501, E0502), pas par le geste.

**C4. Un `T` nu n'est jamais jugé dans le corps.** `holds_a_resource` répond `true` pour `TypeParam` (l. 228), mais `note_whole_read` sort avant d'y arriver (l. 72-74) ; le commentaire de module (l. 11-13) dit qu'un corps générique instancié n'émet aucune note. Une lecture `return self.value` avec `value : T` n'est donc contrôlée nulle part. *Hypothèse à éprouver (sonde S1) : `Box<Buf>.get()` rendrait un alias du tableau, donc un double relâchement.*

**C5. Le raccourci existe et ne porte pas de mot.** `Name { x, y }` est un raccourci de parseur (`struct_literal.rs` l. 10, 26-32) : `own` ne s'écrit pas devant un nom raccourci. `own` sur un tableau ou un objet est refusé (`structs-copy-and-own.md`, Limits : « not accepted; the words take a struct »), et la règle des tableaux et objets est « Decided, not built » (`aggregates.md` l. 340-383, 397-413).

**C6. Pas d'enum récursif, pas de `share` d'enum.**
- Un enum à charge utile ne porte pas un enum à charge utile : `compile_fail/enums/payload_carries_payload_enum.axle` (E0001). Un enum sans charge utile, si, : `compile_pass/enums/payload_carries_enum.axle`.
- `share` d'un struct ou d'un enum est refusé (E0789, `errors.md` l. 775-792, `compile_fail/memory/share_of_an_enum_with_a_payload.axle`).
- Un payload `Shared<T>` s'écrit par `share new` ; sinon E0034 (`compile_fail/memory/plain_new_into_shared_payload.axle`).

**C7. Réaffecter après consommation est accepté sur un `var`.** `apply_lvalue_write` (`diagnostics.rs` l. 90) : une écriture de liaison locale ou de paramètre (`target = …`) rétablit `LiveOwned`. Un `let` ne se réaffecte pas (E0004). `own` sur un champ est E0795 (`errors.md` l. 848-849 ; `compile_fail/structs/own_of_a_struct_field.axle`).

**C8. Un binder de `match` déplace la charge utile.** Un second `match` sur le même enum est E0501 (`compile_fail/ownership/match_payload_binder_scrutinee_moved_twice.axle`, `..._passed_on.axle`).

**C9. La marque d'appel est gardée.** Le registre refuse de retirer `own x` au site d'appel parce que « l'appelant écrit le mot que le paramètre réclame » (`surface-refusals-2026-11.md` l. 25-28). E0795 et E0798 le font respecter (`errors.md` l. 900-925).

**C10. Un qualificateur `own` sur un champ est refusé au parse** (`struct_decl.rs` l. 123-127), au motif « a field owns what its type says » (registre, `decisions/README.md` l. 28).

**C11. Le registre a déjà la direction de R4.** `aggregates.md` l. 344-361 : « Kind (read from the declaration) » ; struct, tableau et objet n'ont « no implicit copy » ; `own a` transfère. C'est « Decided, not built ». SYNTHESE §2 R4 présente le camp A comme nouveau et ne cite pas cette section.

**C12. D1-bis.** Règle 1 : `let` fige ce que le nom désigne (valeur : pas de champ écrit ; handle : contenu écrit). Règle 2 : une `var` tirée d'une place puis partiellement modifiée exige `copy` (`2026-11-23-syntax-review-v0.23.md` l. 62-90). E0799 le porte (`errors.md` l. 927-945).

**C13. La marque sur un paramètre emprunté.** Un paramètre sans mot est prêté : il ne se consomme pas (`keywords.md` l. 56-68 : « a plain parameter is lent the struct and takes neither form (E0795) » ; échantillon `compile_fail/ownership/own_from_borrow.axle`, non relu).

## 2. Les quatre objections

### Objection 1 : `Nom { rows: own rows }` ramène `own` à chaque construction et interdit le raccourci

**Réelle ?** En partie. Ce qui est réel : le raccourci `Nom { rows }` (C5) ne peut pas porter le mot, et `own` n'existe pas encore sur un tableau (C5). Ce qui est faux : le mot n'est pas écrit à chaque construction, seulement devant un champ qui *reçoit* une ressource nommée. Une valeur fraîche (`new f64[n]`, un appel, un littéral) n'en porte pas ; un champ de données pures n'en porte pas non plus.

**Règle (R1).** Un littéral écrit `own` (ou `copy`) devant chaque champ qui reçoit un nom de ressource, raccourci compris (`Matrix { own rows, cols }`), et ne l'écrit pour aucune valeur fraîche ni donnée pure.

**Avant / après.**
```
// aujourd'hui : rows (tableau) entre dans le littéral sans geste, libération « refusée »
return Matrix { rows: rows, cols: n };
// cible
return Matrix { own rows, cols: n };        // rows est morte après le littéral
return Matrix { rows: new f64[n], cols: n }; // fraîche : aucun mot
return Matrix { copy m.rows, cols: m.cols }; // copie écrite
```

**Diagnostics.**
- `Matrix { rows, cols }` : E0794 étendu aux tableaux et objets dans un champ de littéral : « `rows` is an array the literal takes over. Help: write `own rows` to hand it over, or `copy rows` to keep it. »
- `Matrix { own m.rows }` : E0795 (existant) : « `own` takes a variable, not a field. »
- `Matrix { own new f64[n] }` : E0795 (existant) : « `own` written in front of a value with nothing to hand over. »

**Coût.** Le geste sur tableaux et objets (`copy`, `own`) n'existe pas encore (C5). C'est le prérequis le plus lourd de R4, non chiffré : il faut compter les littéraux et affectations de tableaux dans `tests/samples/` et `crates/*/axle_stdlib/`.

### Objection 2 : `let x = n;` sur un `own struct` déplace sans marque, indiscernable d'une copie

**Réelle ?** Oui, si R4 est écrit tel quel : « `own struct` = déplacement à chaque affectation » (SYNTHESE §2 R4) laisse `let x = n;` muet. Le registre a refusé exactement ce cas : leak 2, §3.4 L539-555 (« le déplacement est découvert après coup, par E0501 à la ligne suivante »), et le remède 2 demande un diagnostic immédiat (L595-605). Le même principe est tenu pour les appels (C9). Et `aggregates.md` L350 décide déjà « no implicit copy : `own a` transfers ».

**Règle (R2).** Un `own struct` ou un `own enum` ne se déplace ni ne se copie jamais à une liaison sans mot : `let b = a;` est E0794 à sa ligne, et seul `return` d'une liaison locale reste un transfert muet.

**Avant / après.**
```
own struct Buf { pub data : i32[]; pub len : i32; }
let b = a;          // ✗ E0794 — Buf is an own struct: write own a or copy a
let b = own a;      // ✓ déplacement écrit, a est morte
let c = copy b;     // ✓ copie écrite
```

**Diagnostic.** E0794 (existant), message adapté à la déclaration : « `Buf` is an `own struct`, so `let b = a` would hand it over without a word. Help: write `own a` to hand it over, or `copy a` to keep both. »

**Conséquence honnête.** R2 ne réduit pas le nombre de mots : il déplace le contrôle de l'usage vers la déclaration et rend la marque lisible sur la ligne. Si l'on accepte un `let` muet, camp A perd sa raison d'être et l'on retombe sur le statu quo (E0794 par contenu, C1).

### Objection 3 : dans un corps générique `Box<T>`, la nature dépend de `T`

**Réelle ?** Oui, à deux niveaux.
- Au site d'appel et à l'instanciation : la réponse dépend de `T` (C1). Le constructeur `constructor(own value : T)` de `Box<T>` (`edge_generic_box_class_field_single.axle`) fait porter la marque selon le type instancié (hypothèse, à éprouver).
- Dans le corps : un `T` nu n'est jamais jugé (C4). C'est un trou probable, plus grave que l'objection.

**Règle (R3).** La nature d'un paramètre générique se lit dans sa borne : un `T` nu est un handle (aucun geste, comme un objet aujourd'hui) ; `T : own` ou `T : copy` admet une valeur à ressource ; l'instanciation qui viole la borne est E0601 à l'appel, jamais une différence de sens dans le corps.

**Avant / après.**
```
class Box<T> { pub value : T; … }             // T nu : handle, get() rend un handle
let b = new Box<Point>(new Point(5));           // ✓ handle
let c = new Box<Buf>(Buf { data: [2], len: 1 }); // ✗ E0601 : Buf tient un stockage ; Box admet un handle
own struct Slot<T : own> { pub item : T; }      // ✓ T : own : la valeur entre et sort sans copie
struct Pair<T : copy> { pub a : T; pub b : T; } // ✓ plain : Pair<i32> copie
struct Bad<T> { pub item : T; }                 // ✗ E0823 : un champ T nu exige own struct ou T : copy
```

**Diagnostics.**
- `new Box<Buf>(…)` : E0601 (existant) : « `Buf` holds storage, and `Box` admits a handle only. Help: declare the bound `T : own` on `Box`, or hold a class. »
- `Bad<T>` : E0823 (nouveau, voir §5).
- `new Pair<Buf>(…)` : E0601 (existant) : « `Buf` is not `copy`, so `Pair` cannot hold it. »

**Coût et conséquences.**
- `ArrayList<T>` : le registre D9 dit « `ArrayList<Point>` legal » et « E0604 kept for resource-holding elements ». R3 garde le même comportement, avec E0601 à la place de E0604 : le code change, pas la décision. À trancher dans la stdlib, pas dans la syntaxe.
- `Box<T>` sur classes (`edge_generic_box_class_field_single.axle`) : inchangé, un objet reste un handle.
- Les bornes `own` et `copy` sont nouvelles comme mots de borne : à vérifier dans le parseur des bornes (`T : Trait` existe, `T : own` n'existe pas).

### Objection 4 : arbre d'enums récursif (`own enum`)

**Réelle ?** Le cas, tel qu'écrit, n'est pas écrivable aujourd'hui, et R4 ne le rend pas écrivable (C6).
- `enum Expr { Num(i64), Pair(Expr, Expr) }` : E0001.
- `share Expr::Num(1)` : E0789.
- `Shared<Expr>` en charge utile : impossible sans `share` d'enum, donc E0789.
- Un arbre passe donc par `class` (handle, sans geste) ou par `Shared<classe>`.

Les quatre sous-questions de l'objection :

**(a) Où va `own` à la construction d'un nœud ?** Devant chaque nom de ressource qui entre dans le constructeur, et nulle part sur une valeur fraîche. `Expr::Chain(own node)` si `node` est une liaison ; `Expr::Chain(new Node(…))` sans mot. C'est la règle R1 appliquée aux charges utiles d'enum (aujourd'hui non notées, C3, à étendre).

**(b) `left = Expr::Binary { left: own left, … }` : consommer puis réaffecter.** Possible sur un `var` (C7, `diagnostics.rs` l. 90) ; refusé sur un `let` (E0004) ; refusé sur un champ (`own node.left` : E0795). La réaffectation rétablit la liaison : la règle est déjà la bonne, il faut seulement l'écrire dans le guide. Exemple dans `snippet.axle`, fonction `rebuild`.

**(c) Une fonction recevant un `own enum` impose-t-elle `copy` à chaque lecture ?** Faux tel quel. Un paramètre emprunté (`e : Expr`) est prêté : aucun geste, aucune copie, `e` reste lisible. Un paramètre `own e : Expr` consomme ; l'appelant écrit `own` (E0794/E0798). `copy` n'est dû que si l'on veut garder la valeur après (`copy e` exige que `Node` déclare `clone()`, sinon E0796). Réel en revanche : un binder de `match` qui reçoit `own` consomme (C8).

**(d) Un `own enum` qui contient un `Shared<…>`.** Pas de conflit : `copy` incrémente le compteur, `own` transfère sans changer le compte (`aggregates.md`, « On a string or a Shared<T> it transfers without a count change »). Le payload se construit par `share new` (E0034 sinon). La seule contrainte réelle est C6 : `Shared<enum>` est impossible (E0789), donc `Shared` ne peut porter qu'une classe.

**Règle (R4).** Un enum ne porte ni un enum à charge utile ni un `Shared` d'enum : un arbre s'écrit avec des `class`, et un `own enum` suit R1 et R2 comme un `own struct`.

**Diagnostics.**
- Récursion : E0001 (existant).
- `share` d'un enum : E0789 (existant).
- Construction d'un `own enum` depuis une liaison : E0794 étendu aux charges utiles (nouveau message : « `Expr` is an `own enum`: write `own node` to hand the node over »).
- Second `match` après un binder consommé : E0501 (existant).
- `copy` d'un `own enum` à charge classe sans `clone()` : E0796 (existant).

## 3. Les règles, une phrase chacune

- **R1** : Un littéral écrit `own` (ou `copy`) devant chaque champ qui reçoit un nom de ressource, raccourci compris, et ne l'écrit pour aucune valeur fraîche ni donnée pure.
- **R2** : Un `own struct` ou un `own enum` ne se déplace ni ne se copie jamais à une liaison sans mot ; seul `return` d'une liaison locale reste un transfert muet.
- **R3** : La nature d'un paramètre générique se lit dans sa borne ; un `T` nu est un handle, `T : own` ou `T : copy` admet une valeur à ressource, et la violation est E0601 à l'instanciation.
- **R4** : Un enum ne porte ni enum à charge utile ni `Shared` d'enum ; un arbre passe par `class` ; un `own enum` suit R1 et R2.
- **R5** : Un `struct` dont un champ tient une ressource, ou un `T` nu, se refuse à sa déclaration (E0823) et s'écrit `own struct` ; un struct de données pures ne demande aucun geste.

## 4. Table des cas limites

| # | Cas | Verdict | Code |
|---|---|---|---|
| 1 | `let b = a;`, `a : own struct` | refusé, marque demandée | E0794 |
| 2 | `let b = a;`, `a : Size` (données pures) | copie, rien à écrire | aucun |
| 3 | `return a;`, liaison locale `own struct` | transfert muet, aucun second nom | aucun (hérité) |
| 4 | `return a.buf;`, champ `own struct` | refusé, marque demandée | E0794 |
| 5 | `Matrix { rows, cols }`, `rows` tableau local | refusé | E0794 (étendu aux tableaux) |
| 6 | `Matrix { own rows, cols }` | accepté, `rows` morte | aucun |
| 7 | `Matrix { own new f64[n] }` | marque inutile | E0795 |
| 8 | `Matrix { own m.rows }` (champ) | refusé | E0795 |
| 9 | `copy m.rows` (tableau) | accepté après extension | aucun (nouveau) |
| 10 | `struct Bad<T> { item : T }` | refusé à la déclaration | E0823 (nouveau) |
| 11 | `own struct Slot<T : own>` avec `T = Buf` | accepté | aucun |
| 12 | `new Box<Buf>(…)`, `Box<T>` non borné | refusé à l'instanciation | E0601 |
| 13 | `Pair<i32>` et `Pair<Buf>` avec `T : copy` | `Pair<Buf>` refusé | E0601 |
| 14 | `Box<Point>` (classe, handle) | accepté, sans geste | aucun |
| 15 | `enum Expr { Pair(Expr, Expr) }` | refusé | E0001 |
| 16 | `share Expr::Num(1)` | refusé | E0789 |
| 17 | `var left`, `left = Expr::Chain(own left)` | accepté (consommer puis réaffecter) | aucun |
| 18 | `let fixed`, `fixed = …` | refusé | E0004 |
| 19 | `own node.left` (champ) | refusé | E0795 |
| 20 | `eval(e : Expr)`, lecture après | accepté, prêt | aucun |
| 21 | `drain(own e)` puis `eval(e)` | refusé | E0501 |
| 22 | deux `match e` où un binder a consommé | refusé au second | E0501 |
| 23 | `copy e` d'un `own enum` à `Node` sans `clone()` | refusé | E0796 |
| 24 | `Expr::Tagged(share new Node(…))` | accepté | aucun |
| 25 | `Expr::Tagged(new Node(…))` (sans `share`) | refusé | E0034 |
| 26 | `let v = t;` avec `t : Expr` (own enum) | refusé, marque demandée | E0794 |
| 27 | `own x` sur un paramètre emprunté | refusé | E0795 / E0798 (selon l'appel) |
| 28 | enum sans charge utile (`Level`) | inerte, aucun geste | aucun |
| 29 | tuple `(a, b)` avec `a : Buf` | membre noté | E0794 |
| 30 | `pool[0] = own b;` (tableau de struct) | accepté | aucun |
| 31 | `pool[0] = b;` (tableau de struct) | refusé | E0794 |

Les lignes 5, 9, 10, 26 et 30 demandent du travail de sema (voir §5). Les autres relèvent de codes existants.

## 5. Verdict sur R4

**Oui, le camp A tient, à cinq conditions. Sans la condition 1, il ne tient pas.**

1. **Le geste reste écrit à chaque second nom.** `let`, champ de littéral, argument, élément de tuple, charge utile d'enum, affectation : une marque ou un `copy`, sur la ligne. Seul `return` d'une liaison locale est muet (R2). C'est la condition qui fait que l'objection 2 tombe.
2. **Le raccourci accepte le mot** : `Matrix { own rows, cols }` (R1).
3. **Les génériques ne changent pas de sens selon `T`.** Un `T` nu est un handle ; une valeur à ressource passe par une borne `own` ou `copy`, vérifiée à l'instanciation (R3). Cela ferme la sonde S1 et répond à l'objection 3.
4. **La nature est décidée à la déclaration, et la déclaration est contrôlée.** Un `struct` qui tient une ressource est refusé sans `own` (E0823, R5). C'est ce qui rend le diagnostic stable : l'erreur est à la ligne de `struct`, pas à l'usage, et elle ne change plus avec l'instanciation.
5. **Pas d'enum récursif ; un arbre passe par `class`** (R4). Sans cela l'exemple de l'objection 4 reste non écrivable, et R4 ne le résout pas.

**Ce que camp A gagne** : le diagnostic se place à la déclaration, la dépendance à l'instanciation disparaît (C1), et la règle de `aggregates.md` L350 (« Kind read from the declaration ») devient réelle.

**Ce que camp A ne gagne pas** : aucune marque en moins. Les lignes de `let` sur un `own struct` demandent les mêmes mots qu'aujourd'hui (E0794). Le gain est de lecture et de stabilité, pas de frappe.

**Coûts et prérequis, par ordre de poids** :
- Geste `copy`/`own` sur tableaux et objets (C5, `aggregates.md` L397-413) : le plus lourd, non chiffré.
- Code nouveau E0823 : premier code libre au-delà de E0822 dans le catalogue (`errors.md`) ; à vérifier dans `axle_sema_core/src/error/code.rs` avant d'en réserver un.
- Bornes `own` et `copy` sur les paramètres de type : nouveau mot de borne.
- Extension de E0794 aux tableaux, objets et charges utiles d'enum.
- Décision stdlib : `ArrayList<T>` sur valeurs à ressource (E0604 devient E0601).

**Un autre design ?** Je n'en vois pas de meilleur qui respecte C9 (la marque d'appel est gardée) et D1-bis. Le camp B (copie toujours écrite, `let` refusé pour tout struct à ressource) n'est autre que le statu quo, déjà en vigueur, et ne règle ni le trou de C4 ni la dépendance à l'instanciation (C1).

## 6. Conflits avec le registre

- **K1 : refus du qualificateur `own` sur un champ** (`struct_decl.rs` l. 123-127 ; `decisions/README.md` l. 28, « a field owns what its type says »). R4 met `own` sur le type. Ce n'est pas une contradiction : le principe est le même (la propriété se lit dans le type). Mais SYNTHESE ne cite pas ce précédent ; il faut l'écrire dans R4.
- **K2 : marque d'appel gardée** (`surface-refusals-2026-11.md` l. 25-28). Un `let` muet sur `own struct` (SYNTHESE §2 R4 tel quel) contredit le raisonnement de ce refus : le déplacement doit être écrit sur la ligne. La condition 1 du verdict résout ce conflit.
- **K3 : refus du leak 2** (`2026-11-23-syntax-review-v0.23.md` §3.4 L539-605). Même conflit que K2, sous une autre forme ; le remède 2 du registre demande déjà un diagnostic immédiat.
- **K4 : D1-bis, règle 2, et `let p = h.pos;`** (L89-90 : « `let p = h.pos;` stays a read »). Pour un struct à ressource, ce n'est pas une lecture mais un E0794 (`settle_reads`). D1-bis doit être amendé : « un `let` d'une place reste une lecture pour un struct de données pures ; pour un `own struct`, il exige la marque ».
- **K5 : D9, « E0604 kept for resource-holding elements »**. R3 et R5 déplacent ce refus de la nature du contenu vers une borne et une déclaration. Le registre doit être mis à jour.
- **K6 : « Decided, not built » déjà décidé** (`aggregates.md` L340-361). Le camp A est déjà la direction décidée dans cette page. SYNTHESE le présente comme nouveau : à corriger.
- **K7 : `mut` sur enum**. `keywords.md` (l. 16-18) dit « refused (E0797) » ; `aggregates.md` (l. 243) dit « accepted and changes nothing ». Le conflit est interne aux docs, déjà signalé par SYNTHESE §5 ; il touche R4 car un enum `own` porte la même question.

## 7. Incohérences de SYNTHESE.md (lues en entier)

1. **D8 pour le `if` expression (§2 R10, l. 192-194)** : le registre donne D8 = « One strict `==`… `===` removed » (statut : superseded, `===` gardé). Le `if` expression est **D11** (`2026-11-23-syntax-review-v0.23.md`, tableau des décisions L1216-1230 et statuts ; D11 « Open, decided », §869).
2. **D2 pour la liste `:` des traits (§2 R7, l. 157-158)** : le registre donne D2 = « `mut` means only one thing ». La liste `:` est **D3** (`extends` / `implements`, statut partiel : `extends` analysé, `implements` absent).
3. **Citation de `structs-copy-and-own.md` L25-26 (§5, l. 279)** : SYNTHESE écrit que la page affirme qu'« `let b = a` se lit sans ouvrir le struct ». La page dit l'inverse à la ligne 27 : « Which of the two depends on the fields, so the struct's declaration is where you find out ». Le défaut réel est la phrase de la ligne 25, « A line therefore never copies by surprise », qui laisse croire qu'une ligne suffit. La correction de SYNTHESE doit citer ces deux lignes exactement.

Points à vérifier aussi, sans les compter comme incohérences certaines :
- **§5, simd.md L595 « `let mut` »** : la ligne 595 de `docs/public/vectorisation/simd.md` affiche `var i : i32 = 0;`. Le constat n'est pas reproduit à cette ligne ; il a pu bouger.
- **§2 R4 omet `aggregates.md` L340-361** (K6), qui décide déjà la même chose.

## 8. Sondes à écrire et à lancer (non faites)

- **S1 (trou du corps générique, C4)** : `class Box<T> { pub value : T; constructor(value : T) { self.value = value; } pub fn get(self) : T { return self.value; } }` avec `own struct Buf { pub data : i32[]; }` ; `let b = new Box<Buf>(Buf { data: [1], len: 1 }); let x = b.get();` puis lecture de `x` et de `b`. Hypothèse : aucune note, `x` alias du tableau, double relâchement. Attendu après R3 : E0601 à `new Box<Buf>`.
- **S2 (instanciation, C1)** : `struct Pair<T> { pub a : T; pub b : T; }` ; `let p = Pair<i32> {…}; let q = p;` puis `let r = Pair<Buf> {…}; let s = r;`. Hypothèse : copie pour `i32`, E0794 pour `Buf`.
- **S3 (raccourci, C5)** : `struct Matrix { pub rows : f64[]; pub cols : i32; }` et `Matrix { rows, cols }` avec `rows` local. Hypothèse : accepté sans E0794, release refusée (fuite, pas double libération). À vérifier avec `--emit=hir` et `--alloc-stats`.
- **S4 (flux, C7)** : `var left` consommée puis réaffectée dans une boucle ; et le même schéma sur un champ, pour voir le code levé.

## 9. Fichiers produits

- `/tmp/claude-1000/s/765837966066/scratchpad/round2/01/rapport.md` (ce document)
- `/tmp/claude-1000/s/765837966066/scratchpad/round2/01/snippet.axle` (syntaxe cible, cas 1 à 4, diagnostics en commentaires)
