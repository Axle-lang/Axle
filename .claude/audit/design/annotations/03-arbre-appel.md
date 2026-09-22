# 03 — Plan algorithmique : arbre d'appel complet

> **Statut vérifié le 14 septembre 2026 : non construit.** `AttrResolver`, les
> `validate` par handler et les vues `reflect::*` n'existent pas. Le point
> d'insertion de §8 est devenu moins cher entre-temps : la phase d'analyses et les
> checks bloquants sont des tables (`hir_analyses/schedule.rs`,
> `hir_builder/pipeline/checks_schedule.rs`), donc « insérer ICI » est aujourd'hui
> « ajouter une ligne ».


> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Objet** : l'arbre d'appel cible du moteur, de l'annotation source jusqu'à l'attribut LLVM / la vue réflexive. **Une fonction par cas, nommée sémantiquement.** Chaque point de décision est exhaustif (`match` total, jamais de `_` prématuré) : aucun cas n'est laissé à l'imprévu. Convention : `▸` = fonction, `└─` = appelle, `[CASE]` = branche exhaustive d'un `match`.

---

## Table des matières

1. Légende & invariants de l'arbre
2. Branche RÉSOLUTION (AST.annotations → AttrSet)
3. Branche VALIDATION (par handler, exhaustive sur cible × arité)
4. Branche STAMP (AttrSet → décision HIR)
5. Branche RÉFLEXION (vues compile-time)
6. Branche ÉMISSION (codegen lit AttrSet)
7. Tables d'exhaustivité (tout cas a une feuille)
8. Points d'insertion dans le pipeline existant

---

## 1. Légende & invariants

```
  ▸ fn nom_semantique(args) -> Type           une fonction = une responsabilité
  └─ appelle                                  arête d'appel
  [CASE X]                                     branche d'un match exhaustif
  ✗ erreur typée (jamais panic)                feuille d'échec → Vec<SemanticError>
  ∅ no-op typé                                 feuille neutre (défaut du trait)
```

Invariants tenus par l'arbre :
1. **Totalité** : tout `match` sur `AttrTarget`, `AttrArg`, `AttrId` est exhaustif (CONV-003).
2. **Pas de panic** : toute feuille d'échec renvoie une donnée (`AttrError` → `SemanticError`).
3. **Une seule entrée d'écriture** : seul `AttrResolver` pousse dans un `AttrSet`.
4. **Lecture seule en aval** : `reflect/*` et `attr_emit/*` ne mutent jamais l'`AttrSet`.

---

## 2. Branche RÉSOLUTION — `AST.annotations → AttrSet`

Point d'entrée unique, appelé par chaque site de lowering (fn, classe, champ, param, boucle).

```
▸ AttrResolver::resolve(&mut self, anns: &[Annotation], target: AttrTarget) -> AttrSet
  └─ pour chaque ann ∈ anns :
       ▸ self.registry.resolve_name(&ann.name) -> Option<AttrId>
         [CASE Some(id)] └─ ▸ self.resolve_known(id, ann, target, &mut set)
         [CASE None]     └─ ▸ self.resolve_unknown(ann, target)
  └─ retourne set

▸ AttrResolver::resolve_known(&mut self, id, ann, target, set)
  └─ ▸ build_attr(id, ann) -> Result<Attr, AttrError>          // args AST → AttrArg typés
       [CASE Ok(attr)]
         └─ ▸ self.registry.handler(id).validate(&attr, target, &mut vctx)
              [CASE Ok(())]   └─ ▸ set.push(attr)
              [CASE Err(e)]   └─ ▸ self.emit(SemanticError::from_attr_error(e))   ✗
       [CASE Err(e)]
         └─ ▸ self.emit(SemanticError::from_attr_error(e))                        ✗

▸ AttrResolver::resolve_unknown(&mut self, ann, target)
  └─ ▸ self.emit_warning(SemanticError::attr_unknown_ignored(&ann.name, ann.span))  // formalise l'abandon muet
  // forwards-compat : non bloquant, mais visible (LSP). L'Attr inconnu n'est PAS poussé dans le set.

▸ build_attr(id, ann) -> Result<Attr, AttrError>
  └─ pour chaque arg AST ∈ ann.args :
       ▸ lower_arg(arg) -> Result<AttrArg, AttrError>
         [CASE Positional(expr)] └─ ▸ lower_arg_expr(expr)
         [CASE Named{name, expr}]└─ ▸ AttrArg::Named{ name, box lower_arg_expr(expr)? }

▸ lower_arg_expr(expr) -> Result<AttrArg, AttrError>     // exhaustif sur les littéraux admis
  [CASE IntLiteral(n)]    -> Ok(AttrArg::Int(n))
  [CASE FloatLiteral(f)]  -> Ok(AttrArg::Float(f))
  [CASE BoolLiteral(b)]   -> Ok(AttrArg::Bool(b))
  [CASE CharLiteral(c)]   -> Ok(AttrArg::Char(c))
  [CASE StringLiteral(s)] -> Ok(AttrArg::Str(intern(s)))
  [CASE Identifier(name)] -> Ok(AttrArg::Ident(name))     // ex. @vectorize(disable)
  [CASE _autre_]          -> Err(AttrError::NonLiteralArg{ span })    ✗  // ferme « expr arbitraire »
```

> **Tout argument d'annotation non-littéral est rejeté en une feuille typée** — c'est la
> généralisation de la validation aujourd'hui éparpillée (`extract_link_name` rejette déjà les
> non-strings ; ici tous les handlers en héritent gratuitement).

---

## 3. Branche VALIDATION — par handler, exhaustive sur cible × arité

Chaque handler implémente `validate`. Schéma générique (un handler concret ne traite que ses cas) :

```
▸ <Handler>::validate(&self, attr, target, vctx) -> Result<(), AttrError>
  └─ ▸ check_target(target, SCHEMA.targets)
       [CASE légale]   └─ continue
       [CASE illégale] └─ Err(AttrError::IllegalTarget{ attr: SCHEMA.name, target, span })  ✗
  └─ ▸ check_arity(&attr.args, SCHEMA.arity)
       [CASE exacte]   └─ continue
       [CASE manque]   └─ Err(AttrError::MissingArg{ idx, span })       ✗
       [CASE surplus]  └─ Err(AttrError::TooManyArgs{ span })           ✗
  └─ ▸ check_arg_types(&attr.args, SCHEMA.arg_types)
       [CASE conformes]└─ Ok(())
       [CASE divergence]└─ Err(AttrError::BadArgType{ idx, expected, got, span })  ✗
```

Exemples concrets (les 6 handlers livrés iso-sémantiques) :

```
▸ LinkNameHandler::validate           // remplace extract_link_name + son enum LinkName local
  └─ check_target(target, TARGET_NATIVE_FN)
  └─ check_arity(args, Arity::Exactly(1))
  └─ check_arg_types(args, &[ArgType::NonEmptyStr])
     [CASE Str(s) non vide] -> Ok
     [CASE Str("")  ]       -> Err(BadArgType{ expected: "non-empty string" })  ✗ // = E0xxx malformed_link_name
     [CASE autre]           -> Err(BadArgType{ expected: "string literal" })    ✗

▸ VectorizeHandler::validate          // remplace le parse-error de slot boucle
  └─ check_target(target, TARGET_LOOP)
     [CASE pas une boucle] -> Err(IllegalTarget)   ✗  // = même rejet qu'aujourd'hui hors-slot-boucle
  └─ match args :
     [CASE []]                       -> Ok   (Enable)
     [CASE [Ident("disable")]]       -> Ok   (Disable)
     [CASE [Named{"width", Int(n)}]] -> ▸ check_width(n)
                                          [CASE n>0 ∧ n≤max_lanes] -> Ok (Width n)
                                          [CASE sinon]             -> Err(BadArgType)  ✗
     [CASE _]                        -> Err(BadArgType)  ✗

▸ UnrollHandler::validate
  └─ check_target(target, TARGET_LOOP)
  └─ match args : [CASE [Int(n)] ∧ n>0] -> Ok (Unroll n) ; [CASE _] -> Err  ✗

▸ InlineHandler::validate  └─ check_target(TARGET_FN) ; arity 0       -> Ok
▸ ColdHandler::validate    └─ check_target(TARGET_FN) ; arity 0       -> Ok
▸ DeriveHandler::validate  └─ check_target(TARGET_CLASS) ; chaque arg ∈ DERIVABLE_NAMES
                              [CASE inconnu] -> Err(UnknownDerivable)  ✗
```

---

## 4. Branche STAMP — `AttrSet → décision HIR`

`stamp` est appelé pour les annotations qui *transforment* le HIR ou *stampent* une décision que
codegen lira. Défaut du trait = `∅` (no-op). C'est la place des anciennes passes `hir_analyses`.

```
▸ AttrStampDriver::run(&mut self, prog: &mut HirProgram)
  └─ pour chaque item annoté (fn / classe / champ / boucle) :
       └─ pour chaque attr ∈ item.attrs :
            ▸ registry.handler(attr.id).stamp(&attr, item_mut, &mut sctx)

▸ LinkNameHandler::stamp(attr, ItemMut::Fn(f), _)
  └─ f.link_name = Some(attr.arg_str(0))         // iso : exactement le stamp actuel

▸ VectorizeHandler::stamp(attr, ItemMut::Loop(l), _)
  └─ l.vectorize = Some(attr.to_vectorize_hint()) // iso : remplit le champ HIR de boucle

▸ InlineHandler::stamp(attr, ItemMut::Fn(f), _)
  └─ f.inline_request = InlineHint::Hint          // alimente inline_decision (rapport 06)

▸ DeriveHandler::stamp(attr, ItemMut::Class(c), sctx)
  └─ pour chaque trait demandé : ▸ synthesise_member(c, trait, sctx)   // post-parse, cf. rapport 06
```

> **Migration des faits compilateur (B)** : une analyse comme `cold_fn` devient
> `ColdFnHandler::stamp` enregistré avec `requires: [purity]`. L'ordre, aujourd'hui en prose
> (rapport 01 §2), devient une **donnée vérifiée** par le scheduler L0 `axle_sema_kernel::pass::Pipeline` du
> `axle_sema_kernel`. Détail et séquencement : rapport 06.

---

## 5. Branche RÉFLEXION — vues compile-time (lecture seule)

```
▸ reflect::fields_of(prog, ty) -> Vec<ReflectField>
  └─ ▸ resolve_typedef(prog, ty)
       [CASE Class{fields, base, …}] └─ ▸ flatten_with_base(prog, base, fields)   // champs hérités d'abord
       [CASE Struct{fields, …}]      └─ fields tels quels
       [CASE Enum | Trait | Alias]   └─ ✗ ReflectError::NotAggregate  (feuille typée, pas de panic)
  └─ pour chaque field, idx : ReflectField{ name, ty, index: phys_field_index(ty, idx), attrs }

▸ reflect::methods_of(prog, ty) -> Vec<ReflectMethod>
  └─ ▸ resolve_typedef(prog, ty)
       [CASE Class{methods, …}] └─ map FunctionId → ReflectMethod{ name, sig, attrs }
       [CASE autre]             └─ ✗ ReflectError::NotClass

▸ reflect::attrs_of(prog, item) -> &AttrSet            // total sur ReflectItem
  [CASE Fn(id)]    -> &prog.functions[id].attrs
  [CASE Field(t,i)]-> &reflect::fields_of(prog,t)[i].attrs
  [CASE Class(id)] -> &prog.typedef(id).attrs
  [CASE Param(f,i)]-> &prog.functions[f].params[i].attrs

▸ reflect::has_attr(prog, item, id) -> bool            // alimente le DCE des branches mortes
  └─ reflect::attrs_of(prog, item).has(id)
```

Ces vues sont consommées par : (a) le lowering du module surface `std::reflect` (`getFields<T>()` / `fieldsOf(obj)`, feature future), et
(b) le LSP (hover/complétion). Aucune ne mute, aucune n'alloue de durable.

---

## 6. Branche ÉMISSION — codegen lit l'AttrSet

```
▸ attr_emit::fn_attrs::apply(cg, llvm_fn, f: &HirFunction)
  └─ [if f.attrs.has(INLINE_ALWAYS)] ▸ attr::api::add_fn_enum(ctx, llvm_fn, names::FN_ALWAYSINLINE)
  └─ [if f.attrs.has(COLD)]          ▸ attr::api::add_fn_enum(ctx, llvm_fn, names::FN_COLD)
  // chaque test = un has() ; l'API ctx/attr/api.rs (saine, rapport 01) est réutilisée telle quelle

▸ attr_emit::loop_attrs::attach(cg, latch_br, l: &HirLoop)
  └─ match l.attrs.get(VECTORIZE) :
       [CASE Some(Enable)]  -> attach !llvm.loop vectorize.enable=true
       [CASE Some(Disable)] -> attach vectorize.enable=false
       [CASE Some(Width n)] -> attach vectorize.width=n
       [CASE Some(Unroll n)]-> attach unroll.count=n
       [CASE None]          -> ∅

▸ attr_emit::reflect_table::emit_if_required(cg, prog)
  [CASE aucun type reflect_runtime_required] -> ∅      // ZÉRO octet émis (cas dominant)
  [CASE sinon] └─ pour chaque type marqué : ▸ emit_type_meta(cg, ty)   // table const .rodata (rapport 04)
```

---

## 7. Tables d'exhaustivité (tout cas a une feuille)

### 7.1 `AttrTarget` × résultat de validation

| Cible \ Annotation | `@inline` | `@cold` | `@link_name` | `@vectorize` | `@derive` |
|---|---|---|---|---|---|
| Fn | ✓ | ✓ | ✗ IllegalTarget | ✗ | ✗ |
| Native fn | ✓ | ✓ | ✓ | ✗ | ✗ |
| Class | ✗ | ✗ | ✗ | ✗ | ✓ |
| Field | ✗ | ✗ | ✗ | ✗ | ✗ |
| Loop | ✗ | ✗ | ✗ | ✓ | ✗ |

> Chaque case est une feuille décidée par `check_target` — **aucune n'est « indéfinie »**. Les cases
> ✗ aujourd'hui silencieuses (rapport 01, I-1) deviennent des diagnostics.

### 7.2 `lower_arg_expr` — couverture des littéraux

| Forme AST | Feuille |
|---|---|
| Int / Float / Bool / Char / String / Identifier | `Ok(AttrArg::*)` |
| tout autre (appel, binaire, champ…) | `Err(NonLiteralArg)` |

### 7.3 `resolve_typedef` (réflexion) — couverture des type-defs

| `HirTypeDef` | Feuille |
|---|---|
| Class / Struct | liste de champs (Class : aplatie avec base) |
| Enum / Trait / Alias | `Err(NotAggregate)` typée |

---

## 8. Points d'insertion dans le pipeline existant

```
  SemaPipeline::run_recovering  (orchestrate.rs — inchangé en forme)
    register-names
    freeze
    ┌─────────────────────────────────────────────────────────────────────┐
    │  + INSÉRER ICI :  resolve-attributes                                 │
    │      ▸ AttrResolver::resolve(...) sur chaque déclaration lowerée     │
    │      (juste après lower_bodies, avant les checks bloquants)          │
    └─────────────────────────────────────────────────────────────────────┘
    synth-destructors            (DeriveHandler::stamp s'y branche)
    pre-check
    blocking-checks
    ┌─────────────────────────────────────────────────────────────────────┐
    │  + INSÉRER ICI :  attr-stamp (faits compilateur migrés, rapport 06)  │
    │      ▸ AttrStampDriver::run(...) — un handler par ancien analysis     │
    │      ordonné par `requires`, via le scheduler axle_sema_kernel        │
    └─────────────────────────────────────────────────────────────────────┘
    post-check
    analyses                     (les analyses non-migrées restent ici en phase 1)
    assert-invariants            (+ assert_attrs_resolved)
```

> L'insertion est **additive** : `resolve-attributes` produit les `AttrSet` ; en phase 1, les
> anciens chemins continuent de tourner en parallèle et un debug-assert vérifie que l'`AttrSet`
> contient bien ce que le champ legacy contenait (égalité de sortie). On retire le legacy quand
> l'égalité tient sur tout le corpus (rapport 06).

---

## 9. Synthèse de l'arbre

```
  resolve ──► validate (par handler, total) ──► push AttrSet
                                                   │
                            ┌──────────────────────┼───────────────────────┐
                            ▼                       ▼                       ▼
                       stamp (HIR)            reflect (vues)          attr_emit (LLVM)
                       faits compilateur      LSP + builtins          fn/loop attrs + table opt-in
```

Chaque nœud de l'arbre est une fonction nommée par sa responsabilité ; chaque embranchement est un
`match` exhaustif terminé par une feuille (succès, no-op, ou erreur typée). **Aucun cas n'est laissé
à l'imprévu.**

---

*Fin du document 03. Suite : `05-doublons.md`.*
