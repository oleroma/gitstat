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

    /** What may run in a clone, from its config, of `gitstat_core::phone::guard_json`: JSON in, JSON out. */
    @JvmStatic
    external fun guard(input: String): String

    /** `owner/name` of an address on GitHub, or an empty string, of `gitstat_core::phone::slug`. */
    @JvmStatic
    external fun slug(url: String): String

    /** A repo's health, of `gitstat_core::phone::health_json`: JSON in, JSON out. */
    @JvmStatic
    external fun health(input: String): String

    /** The pull requests with news, of `gitstat_core::phone::news_json`: JSON in, JSON out. */
    @JvmStatic
    external fun news(input: String): String

    /** The query reading a batch of repos, of `gitstat_core::phone_github::details_query`. */
    @JvmStatic
    external fun detailsQuery(repos: String): String

    /** The repos read from GitHub's [response], of `gitstat_core::phone_github::details_json`. */
    @JvmStatic
    external fun details(repos: String, response: String): String

    /** The query reading more of a repo's branches, of `gitstat_core::phone_github::rest_query`. */
    @JvmStatic
    external fun restQuery(input: String): String

    /** The branches read from GitHub's [response], of `gitstat_core::phone_github::rest_json`. */
    @JvmStatic
    external fun rest(input: String, response: String): String

    /** The query reading older history, of `gitstat_core::phone_github::more_query`. */
    @JvmStatic
    external fun moreQuery(input: String): String

    /** The older commits read from GitHub's [response], of `gitstat_core::phone_github::more_json`. */
    @JvmStatic
    external fun more(response: String, count: Int): String
}
