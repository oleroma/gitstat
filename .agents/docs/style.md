# Code style

Short rules for code in every repo, each with a bad and a good example. The examples are Kotlin;
the same holds in Rust and C#.

## Name numbers
Bad: `if (dx > 48) open()`
Good: `const val OPEN_DISTANCE_DP = 48`, then `if (dx > OPEN_DISTANCE_DP) open()`

## One `when` or `match` instead of nested if/else
Bad:
```kotlin
if (a) { if (b) x() else y() } else { if (b) z() else w() }
```
Good:
```kotlin
when {
    a && b -> x()
    a -> y()
    b -> z()
    else -> w()
}
```

## Return early
Bad: `fun f(x: Item?) { if (x != null) { if (x.ready) { use(x) } } }`
Good: `fun f(x: Item?) { if (x == null || !x.ready) return; use(x) }`

## filter and map over hand-built loops
Bad: `val out = mutableListOf<String>(); for (i in items) if (i.on) out.add(i.name)`
Good: `val out = items.filter { it.on }.map { it.name }`

## Plain checks
Bad: `if (list.size == 0)`, `if (flag == true)`
Good: `if (list.isEmpty())`, `if (flag)`

## No unused parameters
Bad: a parameter passed down three calls and never read.
Good: remove it, and add it back when code reads it.
