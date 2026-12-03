package gitstat.core

/**
 * The shared Rust core (`core/` at the repo's root), loaded as `android/native`'s library: on
 * the phone from the app, in tests from the repo's `build/target`.
 */
object Native {
    init {
        System.loadLibrary("gitstat_native")
    }

    /** The tree layout of `gitstat_core::phone::layout_json`: JSON in, JSON out. */
    @JvmStatic
    external fun layout(input: String): String

    /** A clone's state in words, of `gitstat_core::phone::status_json`: JSON in, JSON out. */
    @JvmStatic
    external fun status(input: String): String

    /** A repo's health, of `gitstat_core::phone::health_json`: JSON in, JSON out. */
    @JvmStatic
    external fun health(input: String): String

    /** The pull requests with news, of `gitstat_core::phone::news_json`: JSON in, JSON out. */
    @JvmStatic
    external fun news(input: String): String
}
