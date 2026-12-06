//! A board's friendly default name, such as `brave-otter` (CADR-0293; contract request WS-FW-16 §2).
//!
//! the maintainer, 2026-12-06: "a friendly name automatically so no one is thinking about \"3f2a\" ... one or two
//! words from a list". The name comes from the board's unique id alone, so a board keeps it until its owner
//! renames it, nothing needs storing, and the firmware and the `plisp` command compute the same one.
//!
//! The rule, version 1: take SHA-256 of `plisp-name/1` and a zero byte, then the id as lower-case hex text (the
//! `:id` of `(board/info)` and the `id` of the mDNS record). The first byte picks the adjective, the second the
//! noun. 256 x 256 = 65,536 names. Two boards on one network that get the same name are told apart by mDNS
//! (the second becomes `brave-otter-2`). The lists are append-never: changing a word renames boards.
#![no_std]

extern crate alloc;
use alloc::string::String;
use sha2::{Digest, Sha256};

/// The default name for the board with this id (lower-case hex text; other case is folded).
pub fn default_name(id: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"plisp-name/1\0");
    for b in id.bytes() {
        h.update([b.to_ascii_lowercase()]);
    }
    let d = h.finalize();
    let mut s = String::from(ADJECTIVES[d[0] as usize]);
    s.push('-');
    s.push_str(NOUNS[d[1] as usize]);
    s
}

/// Is `name` a board name the owner may set: 1 to 32 of `a`-`z`, `0`-`9` and `-`, starting with a letter and not
/// ending with `-` (one DNS label, so `<name>.local` works).
pub fn valid(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[b.len() - 1] != b'-'
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Kind, short words: nothing negative, no brands.
pub const ADJECTIVES: [&str; 256] = [
    "able", "agile", "airy", "amber", "ample", "apt", "azure", "balmy", "beamy", "bold", "brave",
    "breezy", "bright", "brisk", "bubbly", "busy", "calm", "candid", "carefree", "cheery", "chill",
    "chipper", "clever", "cloudy", "comfy", "cool", "cosmic", "cozy", "crisp", "cuddly", "curly",
    "curious", "dandy", "daring", "dainty", "dapper", "dashing", "dazzling", "deft", "dewy",
    "dizzy", "dreamy", "eager", "early", "earnest", "easy", "elated", "epic", "fair", "fancy",
    "fast", "feisty", "fiery", "fine", "firm", "fizzy", "fleet", "fluffy", "fond", "free", "fresh",
    "frisky", "frosty", "fuzzy", "gentle", "giddy", "glad", "gleaming", "glossy", "golden", "good",
    "grand", "happy", "hardy", "hazy", "hearty", "helpful", "heroic", "honest", "hopeful",
    "humble", "icy", "ideal", "jaunty", "jazzy", "jolly", "jovial", "joyful", "keen", "kind",
    "kindly", "lively", "lofty", "loyal", "lucky", "lucid", "lush", "magic", "merry", "mighty",
    "mellow", "minty", "misty", "modest", "mossy", "neat", "nifty", "nimble", "noble", "novel",
    "peppy", "perky", "placid", "plucky", "plush", "polite", "proud", "quick", "quiet", "quirky",
    "rapid", "ready", "regal", "rosy", "royal", "ruddy", "rustic", "sandy", "savvy", "scenic",
    "sharp", "shiny", "silky", "silver", "sincere", "sleek", "smart", "smiley", "smooth", "snappy",
    "snowy", "snug", "soft", "solar", "sonic", "spry", "spicy", "sporty", "starry", "steady",
    "stellar", "sterling", "stout", "sturdy", "sunny", "super", "swift", "tidy", "tiny",
    "tranquil", "trusty", "upbeat", "useful", "valiant", "velvet", "vivid", "warm", "wavy", "wild",
    "windy", "wise", "witty", "woolly", "zany", "zesty", "zippy", "brassy", "bronze", "cobalt",
    "coral", "crimson", "cyan", "indigo", "ivory", "jade", "lemon", "lilac", "lime", "maroon",
    "mint", "navy", "ochre", "olive", "peach", "pearl", "plum", "ruby", "rusty", "saffron",
    "scarlet", "teal", "topaz", "violet", "blue", "green", "red", "pink", "purple", "orange",
    "yellow", "white", "silent", "gallant", "genial", "graceful", "handy", "jumpy", "lanky",
    "leafy", "limber", "lunar", "mild", "nautical", "oaken", "patient", "peaceful", "pebbly",
    "pine", "poised", "prime", "pure", "radiant", "rainy", "robust", "rolling", "round", "rugged",
    "serene", "glowing", "snazzy", "stormy", "sugary", "sweet", "tender", "thrifty", "toasty",
    "tropic", "twinkly", "unique", "vast", "vernal", "vital", "wintry", "young", "zealous", "zen",
];

/// Animals, nature and friendly things.
pub const NOUNS: [&str; 256] = [
    "otter", "badger", "beaver", "bison", "bunny", "camel", "cat", "cheetah", "chick", "colt",
    "cougar", "coyote", "crab", "crane", "cricket", "deer", "dingo", "dolphin", "donkey", "dove",
    "duck", "eagle", "egret", "elk", "falcon", "fawn", "ferret", "finch", "fox", "frog", "gazelle",
    "gecko", "gerbil", "gibbon", "goose", "gopher", "heron", "hippo", "horse", "husky", "ibis",
    "iguana", "jaguar", "jay", "kitten", "koala", "lamb", "lark", "lemur", "leopard", "lion",
    "llama", "lynx", "macaw", "magpie", "marmot", "meerkat", "mink", "mole", "moose", "moth",
    "newt", "ocelot", "okapi", "orca", "osprey", "owl", "ox", "panda", "parrot", "pelican",
    "penguin", "pigeon", "pika", "pony", "possum", "puffin", "puma", "quail", "rabbit", "raven",
    "robin", "salmon", "seal", "shrew", "sloth", "snail", "sparrow", "squid", "stork", "swan",
    "tapir", "tiger", "toad", "toucan", "trout", "turtle", "walrus", "wombat", "wren", "yak",
    "zebra", "acorn", "anchor", "apple", "arrow", "aspen", "aurora", "banjo", "barley", "basil",
    "beacon", "bell", "berry", "birch", "biscuit", "blossom", "breeze", "brook", "bubble",
    "button", "cactus", "candle", "canyon", "carrot", "cedar", "cello", "cherry", "clover",
    "cloud", "cocoa", "comet", "compass", "cookie", "copper", "cosmos", "cotton", "crayon",
    "creek", "crystal", "daisy", "delta", "dune", "ember", "fable", "feather", "fig", "flute",
    "fossil", "galaxy", "garden", "geyser", "ginger", "glacier", "globe", "grape", "harbor",
    "harp", "hazel", "honey", "island", "ivy", "jelly", "jewel", "kayak", "kettle", "kite",
    "lagoon", "lantern", "lava", "lily", "lotus", "maple", "marble", "meadow", "melon", "meteor",
    "mitten", "moon", "mango", "nectar", "nova", "nutmeg", "oak", "oasis", "ocean", "orbit",
    "orchid", "pebble", "pepper", "piano", "pickle", "planet", "pond", "poppy", "prairie",
    "pretzel", "prism", "pumpkin", "quartz", "quill", "radar", "rain", "reef", "ribbon", "river",
    "rocket", "saddle", "sail", "sequoia", "shell", "sky", "sprout", "star", "stone", "summit",
    "sun", "teapot", "thistle", "thunder", "tide", "timber", "trail", "tulip", "tundra", "valley",
    "violin", "waffle", "wave", "willow", "window", "wind", "yarn", "yeti", "zephyr", "pixel",
    "robot", "gadget", "widget", "beetle", "bee", "ladybug", "rover", "sprocket", "gizmo", "canoe",
    "tractor", "bagel", "muffin", "noodle", "tofu", "taco", "mochi", "cobbler", "sundae",
    "narwhal",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_whole_and_distinct() {
        let mut all: alloc::vec::Vec<&str> =
            ADJECTIVES.iter().chain(NOUNS.iter()).copied().collect();
        assert!(all.iter().all(|w| w.len() <= 8 && valid(w)));
        all.sort_unstable();
        let n = all.len();
        all.dedup();
        assert_eq!(all.len(), n, "a word is twice in the lists");
    }

    #[test]
    fn the_same_id_gives_the_same_name() {
        // Pinned: the firmware's own test must give the same answers (WS-FW-16 §2).
        assert_eq!(default_name("a0b1c2d3e4f5"), default_name("A0B1C2D3E4F5"));
        assert_eq!(default_name("a0b1c2d3e4f5"), "elated-lemur");
        assert_eq!(default_name("dc5475c3a1b0"), "plucky-fig");
        assert_eq!(default_name("0"), "placid-melon");
        assert_ne!(default_name("a0b1c2d3e4f5"), default_name("a0b1c2d3e4f6"));
    }

    #[test]
    fn names() {
        assert!(valid("kitchen") && valid("brave-otter-2") && valid("a"));
        assert!(!valid("") && !valid("2go") && !valid("end-") && !valid("Big") && !valid("a.b"));
        assert!(!valid("abcdefghijabcdefghijabcdefghijabc"));
    }
}
