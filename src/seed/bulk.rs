//! Generated demo announcements, so that listings are long enough to page
//! through. Titles, abstracts and results are assembled from templates by a
//! seeded generator: every run produces the same papers (only the dates move
//! with the current day).

use std::collections::HashSet;

use crate::doc::{self, AiDisclosure, Author, Categories, Collaboration, Evidence, FrontMatter, ManuscriptInfo};

/// Sample researchers who author most of the generated announcements.
pub const RESEARCHERS: &[&str] = &[
    "Ines Example", "Jun Sample", "Kofi Specimen", "Lena Placeholder", "Mateo Example", "Nadia Sample",
    "Omar Specimen", "Priya Placeholder", "Quentin Example", "Rosa Sample", "Sven Specimen", "Tomoko Placeholder",
    "Uma Example", "Viktor Sample", "Wen Specimen", "Ximena Placeholder", "Yusuf Example", "Zofia Sample",
    "Amara Specimen", "Bastian Placeholder", "Chiara Example", "Dmitri Sample", "Elif Specimen", "Farid Placeholder",
];

/// Sample co-authors who have no account.
const GUESTS: &[&str] = &["Gabriel Sample", "Hana Example", "Ivo Specimen", "Julia Placeholder", "Kenji Example", "Lucia Sample"];

/// xorshift64*: small, deterministic, good enough for demo data.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Algorithm,
    Bound,
    Structure,
}

/// MSC2020 codes for the keywords of the mathematics topics.
const KEYWORD_MSC: &[(&str, &str)] = &[
    ("Ramsey theory", "05D10"),
    ("extremal combinatorics", "05C35"),
    ("probabilistic method", "05D40"),
    ("graph colouring", "05C15"),
    ("graph minors", "05C83"),
    ("random graphs", "05C80"),
    ("percolation", "60K35"),
    ("Markov chains", "60J10"),
    ("additive combinatorics", "11B30"),
    ("sum-product phenomena", "11B30"),
    ("convex optimization", "90C25"),
    ("linear programming", "90C05"),
    ("sum of squares", "90C22"),
];

struct Topic {
    primary: &'static str,
    secondary: &'static [&'static str],
    kind: Kind,
    keywords: &'static [&'static str],
    subjects: &'static [&'static str],
    settings: &'static [&'static str],
    /// Completes "We show that …"; starts with a lowercase word.
    claims: &'static [&'static str],
    techniques: &'static [&'static str],
}

const ALGORITHM_TITLES: &[&str] = &[
    "Faster algorithms for {}",
    "Near-optimal algorithms for {}",
    "A simple algorithm for {}",
    "Deterministic algorithms for {}",
    "Improved approximations for {}",
    "Almost-linear time {}",
];
const BOUND_TITLES: &[&str] = &[
    "Lower bounds for {}",
    "Tight bounds for {}",
    "On the complexity of {}",
    "New lower bounds for {}",
    "Optimal bounds for {}",
    "Barriers for {}",
];
const STRUCTURE_TITLES: &[&str] = &["New bounds on {}", "On {}", "A note on {}", "Improved estimates for {}", "The structure of {}", "Remarks on {}"];

static TOPICS: &[Topic] = &[
    Topic {
        primary: "cs.DS",
        secondary: &["cs.DM"],
        kind: Kind::Algorithm,
        keywords: &["shortest paths", "graph algorithms", "distance oracles"],
        subjects: &["single-source shortest paths", "negative-weight shortest paths", "approximate distance oracles"],
        settings: &["", " in directed graphs", " in the CONGEST model", " on minor-free graphs"],
        claims: &[
            "single-source shortest paths with real non-negative weights can be computed in $O(m \\log^{2/3} n)$ time in the comparison-addition model",
            "shortest paths with integer weights in $[-W, W]$ can be computed in $m^{1+o(1)} \\log W$ time",
            "every graph admits a distance oracle of size $O(n^{1+1/k})$ with stretch $2k-1$ and query time $O(1)$",
        ],
        techniques: &[
            "The algorithm combines a recursive partition of the vertex set with a bounded variant of the Bellman–Ford algorithm.",
            "The main new ingredient is a low-diameter decomposition in which each edge is cut with probability $O(\\log n / D)$.",
        ],
    },
    Topic {
        primary: "cs.DS",
        secondary: &["math.OC"],
        kind: Kind::Algorithm,
        keywords: &["matchings", "network flows", "interior point methods"],
        subjects: &["bipartite matching", "minimum-cost flow", "maximum flow"],
        settings: &["", " in dynamic graphs", " in the semi-streaming model", " with vertex capacities"],
        claims: &[
            "a maximum matching in a bipartite graph with $m$ edges can be found in $m^{1+o(1)}$ time",
            "a $(1-\\varepsilon)$-approximate maximum matching can be maintained with $O(\\operatorname{poly}(1/\\varepsilon))$ amortised update time",
            "minimum-cost flows with polynomially bounded costs can be computed deterministically in $m^{1+o(1)}$ time",
        ],
        techniques: &[
            "We run an interior point method in which every step is solved approximately by a dynamic data structure.",
            "The analysis uses an $\\ell_1$-based potential function and a new rounding scheme for fractional matchings.",
        ],
    },
    Topic {
        primary: "cs.DS",
        secondary: &["cs.FL"],
        kind: Kind::Algorithm,
        keywords: &["string algorithms", "edit distance", "pattern matching"],
        subjects: &["edit distance", "pattern matching with mismatches", "longest common subsequence"],
        settings: &["", " in the streaming model", " on compressed strings", " with $k$ errors"],
        claims: &[
            "the edit distance of two strings of length $n$ can be approximated within a constant factor in $\\tilde O(n)$ time",
            "all occurrences of a pattern of length $m$ with at most $k$ mismatches can be reported in $\\tilde O(n + k^2 n/m)$ time",
            "the bounded edit distance problem can be solved in $O(n + k^{2})$ time for strings of length $n$",
        ],
        techniques: &[
            "The algorithm relies on a new periodicity lemma for approximate occurrences.",
            "We reduce to a small number of instances with structured alignments and solve each with dynamic programming.",
        ],
    },
    Topic {
        primary: "cs.DS",
        secondary: &["cs.IT"],
        kind: Kind::Algorithm,
        keywords: &["streaming", "sketching", "heavy hitters"],
        subjects: &["heavy hitters", "distinct elements", "graph sketching"],
        settings: &["", " in turnstile streams", " in the sliding-window model", " against adaptive adversaries"],
        claims: &[
            "the $\\ell_2$ heavy hitters of a turnstile stream can be found with $O(\\varepsilon^{-2} \\log n)$ words of space",
            "the number of distinct elements can be estimated within $1 \\pm \\varepsilon$ using $O(\\varepsilon^{-2} + \\log n)$ bits",
            "connectivity of a dynamic graph stream can be decided with $O(n \\log^2 n)$ bits of space",
        ],
        techniques: &[
            "The sketch is a linear map with $O(\\log n)$-wise independent hash functions, analysed with a chaining argument.",
            "Robustness against adaptive updates is obtained by differential privacy applied to independent copies of the sketch.",
        ],
    },
    Topic {
        primary: "cs.DS",
        secondary: &["cs.GT"],
        kind: Kind::Algorithm,
        keywords: &["online algorithms", "competitive analysis", "learning-augmented algorithms"],
        subjects: &["online bipartite matching", "the $k$-server problem", "online caching"],
        settings: &["", " with predictions", " in the random-order model", " on trees"],
        claims: &[
            "there is a $0.52$-competitive algorithm for online bipartite matching with general vertex arrivals",
            "the $k$-server problem on trees admits an $O(\\log^2 k)$-competitive randomized algorithm",
            "caching with predictions admits an algorithm that is $O(1)$-consistent and $O(\\log k)$-robust",
        ],
        techniques: &[
            "We use an online primal–dual framework with a new correlated rounding scheme.",
            "The algorithm follows mirror descent with an entropic regulariser over a multiscale embedding.",
        ],
    },
    Topic {
        primary: "cs.CC",
        secondary: &["cs.DM"],
        kind: Kind::Bound,
        keywords: &["circuit complexity", "lower bounds", "Boolean functions"],
        subjects: &["$\\mathsf{ACC}^0$ circuits", "de Morgan formulas", "monotone circuits"],
        settings: &["", " computing explicit functions", " of depth three"],
        claims: &[
            "there is an explicit function in $\\mathsf{E}^{\\mathsf{NP}}$ that requires $\\mathsf{ACC}^0$ circuits of size $2^{n^{\\Omega(1)}}$",
            "the Andreev function requires de Morgan formulas of size $n^{3-o(1)}$",
            "every monotone circuit computing the $k$-clique function on $n$ vertices has size $n^{\\Omega(\\sqrt k)}$",
        ],
        techniques: &[
            "The proof uses the random restriction method with a shrinkage exponent of $3$.",
            "We combine an algorithm for a satisfiability problem with the easy-witness lemma.",
        ],
    },
    Topic {
        primary: "cs.CC",
        secondary: &["cs.IT"],
        kind: Kind::Bound,
        keywords: &["communication complexity", "lifting theorems", "lower bounds"],
        subjects: &["set disjointness", "the log-rank conjecture", "lifting theorems"],
        settings: &["", " in the number-on-forehead model", " with small gadgets"],
        claims: &[
            "the randomized communication complexity of set disjointness with $k$ players in the number-on-forehead model is $\\Omega(\\sqrt n / 2^k)$",
            "every Boolean matrix of rank $r$ has a deterministic protocol of cost $O(\\sqrt r)$",
            "query-to-communication lifting holds with gadgets of size $O(\\log n)$",
        ],
        techniques: &["The argument is based on the information complexity of a distributional version of the problem.", "We use a new structure-versus-randomness decomposition of rectangles."],
    },
    Topic {
        primary: "cs.CC",
        secondary: &["cs.LO"],
        kind: Kind::Bound,
        keywords: &["proof complexity", "resolution", "SAT solving"],
        subjects: &["resolution proofs", "cutting planes", "the pigeonhole principle"],
        settings: &["", " of random $k$-CNFs", " in bounded depth"],
        claims: &[
            "random $3$-CNF formulas with $\\Delta n$ clauses require resolution refutations of size $2^{\\Omega(n/\\Delta^{2})}$",
            "the clique-colouring formulas require cutting planes refutations of size $2^{n^{\\Omega(1)}}$",
            "every bounded-depth Frege proof of the pigeonhole principle on $n$ holes has size $2^{n^{\\Omega(1)}}$",
        ],
        techniques: &["The proof uses a width lower bound and a new expansion property of the clause–variable graph.", "We adapt the switching lemma to a family of restrictions that respect the matching structure."],
    },
    Topic {
        primary: "cs.CC",
        secondary: &["cs.DS"],
        kind: Kind::Bound,
        keywords: &["hardness of approximation", "PCP", "unique games"],
        subjects: &["Max-Cut", "label cover", "vertex cover on $k$-uniform hypergraphs"],
        settings: &["", " under the Unique Games Conjecture", " assuming $\\mathsf{P} \\ne \\mathsf{NP}$"],
        claims: &[
            "it is $\\mathsf{NP}$-hard to approximate Max-Cut on graphs of maximum degree $d$ within $0.879 + O(1/\\sqrt d)$",
            "label cover with alphabet size $q$ is hard to approximate within $q^{-1+\\varepsilon}$ for every $\\varepsilon > 0$",
            "vertex cover on $k$-uniform hypergraphs is hard to approximate within $k - 1 - \\varepsilon$",
        ],
        techniques: &["The reduction uses a long-code test analysed with hypercontractivity.", "We give a new PCP with perfect completeness based on a low-degree test over the binary field."],
    },
    Topic {
        primary: "cs.CC",
        secondary: &["math.CO"],
        kind: Kind::Algorithm,
        keywords: &["pseudorandomness", "derandomization", "polynomial identity testing"],
        subjects: &["pseudorandom generators for read-once branching programs", "polynomial identity testing", "hitting sets for small-width programs"],
        settings: &["", " in logarithmic space", " for constant-depth circuits"],
        claims: &[
            "there is an explicit pseudorandom generator with seed length $O(\\log n \\cdot \\log(1/\\varepsilon))$ for width-$3$ read-once branching programs",
            "identity testing of constant-depth arithmetic circuits can be done deterministically in time $n^{O(\\log \\log n)}$",
            "hitting sets for width-$w$ programs of length $n$ can be constructed in space $O(\\log n \\cdot \\log w)$",
        ],
        techniques: &["The construction iterates a weighted version of the Nisan–Zuckerman generator.", "We use a low-degree hardness-versus-randomness argument with a new lower bound for set-multilinear circuits."],
    },
    Topic {
        primary: "quant-ph",
        secondary: &["cs.CC", "cs.DS"],
        kind: Kind::Algorithm,
        keywords: &["quantum algorithms", "Hamiltonian simulation", "quantum walks"],
        subjects: &["Hamiltonian simulation", "quantum walks on graphs", "quantum linear systems"],
        settings: &["", " with sparse access", " in the query model"],
        claims: &[
            "a $d$-sparse Hamiltonian can be simulated for time $t$ with $O(d t \\|H\\|_{\\max} + \\log(1/\\varepsilon))$ queries",
            "a marked vertex in any reversible Markov chain can be found with $O(\\sqrt{HT})$ quantum walk steps",
            "linear systems with condition number $\\kappa$ can be solved to precision $\\varepsilon$ with $O(\\kappa \\log(1/\\varepsilon))$ queries",
        ],
        techniques: &["The algorithm uses quantum signal processing with a new polynomial approximation of the sign function.", "We combine a discrete adiabatic theorem with a filtering step based on eigenstate projection."],
    },
    Topic {
        primary: "quant-ph",
        secondary: &["cs.IT"],
        kind: Kind::Structure,
        keywords: &["quantum error correction", "LDPC codes", "fault tolerance"],
        subjects: &["quantum LDPC codes", "fault-tolerant quantum computation", "the threshold of the surface code"],
        settings: &["", " with constant overhead", " under circuit-level noise"],
        claims: &[
            "there are quantum LDPC codes with linear dimension and distance that admit a linear-time decoder",
            "fault-tolerant quantum computation is possible with constant space overhead and quasi-polylogarithmic time overhead",
            "the surface code under circuit-level depolarising noise has threshold at least $0.5\\%$",
        ],
        techniques: &["The codes are lifted products of classical Tanner codes with local codes of high robustness.", "The proof uses a renormalisation argument for the decoder on a hierarchy of coarse-grained lattices."],
    },
    Topic {
        primary: "cs.CR",
        secondary: &["cs.CC"],
        kind: Kind::Structure,
        keywords: &["lattice-based cryptography", "zero knowledge", "obfuscation"],
        subjects: &["lattice-based signatures", "succinct zero-knowledge arguments", "indistinguishability obfuscation"],
        settings: &["", " from standard assumptions", " in the random oracle model"],
        claims: &[
            "there are succinct non-interactive arguments for $\\mathsf{NP}$ with proofs of size $O(\\lambda \\log n)$ from the learning with errors assumption",
            "lattice-based signatures with security reductions losing only a factor $O(q)$ exist under the SIS assumption",
            "indistinguishability obfuscation for all circuits follows from three well-founded assumptions",
        ],
        techniques: &["The construction uses a new lossy mode for the Fiat–Shamir transform.", "Security is proved by a hybrid argument over a tree of correlated keys."],
    },
    Topic {
        primary: "cs.IT",
        secondary: &["math.CO", "cs.CC"],
        kind: Kind::Structure,
        keywords: &["coding theory", "list decoding", "locally decodable codes"],
        subjects: &["list decoding of Reed–Solomon codes", "locally decodable codes", "Reed–Muller codes"],
        settings: &["", " over small fields", " with sublinear locality"],
        claims: &[
            "random linear codes of rate $1 - H(p) - \\varepsilon$ are list decodable from a $p$ fraction of errors with lists of size $O(1/\\varepsilon)$",
            "every $3$-query locally decodable code of length $N$ for $k$-bit messages satisfies $N \\ge 2^{\\Omega(k^{1/4})}$",
            "Reed–Muller codes achieve capacity on the binary symmetric channel",
        ],
        techniques: &["The argument uses a new bound on the number of codewords in Hamming balls via the polynomial method.", "We combine a hypergraph container argument with spectral bounds for Kikuchi matrices."],
    },
    Topic {
        primary: "cs.GT",
        secondary: &["econ.TH", "cs.DS"],
        kind: Kind::Algorithm,
        keywords: &["algorithmic game theory", "mechanism design", "fair division"],
        subjects: &["fair division of indivisible goods", "approximate Nash equilibria", "revenue-optimal auctions"],
        settings: &["", " with additive valuations", " in two-player games"],
        claims: &[
            "an allocation that is envy-free up to any good exists for four agents with additive valuations",
            "a $0.33$-approximate Nash equilibrium of a bimatrix game can be computed in polynomial time",
            "selling items separately extracts an $\\Omega(1/\\log n)$ fraction of the optimal revenue for subadditive buyers",
        ],
        techniques: &["The proof is a careful potential argument over envy graphs.", "We reduce the problem to a fixed point of a piecewise linear map and analyse it with a new gradient method."],
    },
    Topic {
        primary: "cs.LG",
        secondary: &["stat.ML", "cs.DS"],
        kind: Kind::Bound,
        keywords: &["learning theory", "sample complexity", "online learning"],
        subjects: &["learning halfspaces", "PAC learning with noise", "online learning with experts"],
        settings: &["", " under Massart noise", " with bounded memory"],
        claims: &[
            "halfspaces in $\\mathbb{R}^d$ under Massart noise can be learned to error $\\eta + \\varepsilon$ in time $\\operatorname{poly}(d, 1/\\varepsilon)$",
            "every learner for parities over $\\{0,1\\}^n$ with fewer than $n^2/20$ bits of memory needs $2^{\\Omega(n)}$ samples",
            "the minimax regret of prediction with $N$ experts over $T$ rounds is $\\sqrt{T \\log N / 2}\\,(1+o(1))$",
        ],
        techniques: &["The algorithm is an iterative reweighting scheme analysed with a localisation argument.", "The lower bound follows from a branching-program argument and an extractor property of the inner product."],
    },
    Topic {
        primary: "cs.CG",
        secondary: &["cs.DS"],
        kind: Kind::Algorithm,
        keywords: &["computational geometry", "range searching", "clustering"],
        subjects: &["range searching", "Euclidean $k$-center", "planar point location"],
        settings: &["", " in the plane", " in fixed dimension"],
        claims: &[
            "semialgebraic range searching in the plane admits a structure with $O(n)$ space and $O(n^{1/2+\\varepsilon})$ query time",
            "Euclidean $k$-center in $\\mathbb{R}^d$ admits a $(1+\\varepsilon)$-approximation in time $2^{O(k \\log k / \\varepsilon^{d})} n$",
            "planar point location can be done with $\\log_2 n + O(\\sqrt{\\log n})$ comparisons and linear space",
        ],
        techniques: &["The data structure is built on polynomial partitioning with a carefully chosen degree.", "We use a shifted quadtree and a dynamic programme over well-separated pairs."],
    },
    Topic {
        primary: "cs.LO",
        secondary: &["cs.PL", "math.LO"],
        kind: Kind::Structure,
        keywords: &["logic in computer science", "type theory", "model checking"],
        subjects: &["dependent type theory", "the modal $\\mu$-calculus", "first-order model checking"],
        settings: &["", " on sparse structures", " with univalence"],
        claims: &[
            "model checking first-order logic is fixed-parameter tractable on every class of graphs of bounded twin-width given with a contraction sequence",
            "the satisfiability problem of the modal $\\mu$-calculus with $k$ fixpoint alternations can be solved in quasi-polynomial time",
            "normalisation holds for a cubical type theory with a univalent universe",
        ],
        techniques: &["The proof is by a game-theoretic argument with a new notion of attractor decomposition.", "We construct a model in presheaves over a category of contexts and use a gluing argument."],
    },
    Topic {
        primary: "cs.FL",
        secondary: &["cs.LO"],
        kind: Kind::Bound,
        keywords: &["automata theory", "vector addition systems", "regular languages"],
        subjects: &["reachability in vector addition systems", "unambiguous automata", "tree automata"],
        settings: &["", " in fixed dimension", " over infinite words"],
        claims: &[
            "reachability in two-dimensional vector addition systems with states is $\\mathsf{PSPACE}$-complete for binary updates",
            "complementing an unambiguous automaton with $n$ states may require $n^{\\Omega(\\log n)}$ states",
            "language inclusion for unambiguous tree automata can be decided in polynomial time",
        ],
        techniques: &["The upper bound uses a new bound on the length of shortest runs via linear path schemes.", "We give a fooling-set argument based on a family of rank-deficient matrices."],
    },
    Topic {
        primary: "cs.DC",
        secondary: &["cs.DS"],
        kind: Kind::Algorithm,
        keywords: &["distributed algorithms", "LOCAL model", "consensus"],
        subjects: &["distributed graph colouring", "Byzantine consensus", "maximal independent set"],
        settings: &["", " in the LOCAL model", " under partial synchrony"],
        claims: &[
            "a $(\\Delta+1)$-colouring can be computed deterministically in $O(\\log^2 \\Delta \\cdot \\log n)$ rounds of the LOCAL model",
            "Byzantine agreement among $n$ parties tolerating $t < n/3$ faults can be reached with $O(n t)$ messages",
            "a maximal independent set can be computed in $O(\\log \\Delta + \\operatorname{poly}(\\log\\log n))$ randomized rounds",
        ],
        techniques: &["The algorithm uses network decompositions with low-diameter clusters and a rounding of fractional colourings.", "We combine a graded consensus primitive with committee sampling."],
    },
    Topic {
        primary: "math.CO",
        secondary: &["cs.DM"],
        kind: Kind::Structure,
        keywords: &["Ramsey theory", "extremal combinatorics", "probabilistic method"],
        subjects: &["the Ramsey numbers $R(4,t)$", "off-diagonal Ramsey numbers", "hypergraph Turán densities"],
        settings: &["", " for sparse graphs", " in $3$-uniform hypergraphs"],
        claims: &[
            "the Ramsey numbers satisfy $R(4,t) = \\Omega(t^3 / \\log^4 t)$",
            "for every fixed $k \\ge 3$ we have $R(k, t) \\ge t^{(k+1)/2 - o(1)}$",
            "the Turán density of the tetrahedron $K_4^{(3)}$ is at most $0.5617$",
        ],
        techniques: &["The construction is a random algebraic graph refined by a nibble process.", "The upper bound is computed with flag algebras and certified in exact rational arithmetic."],
    },
    Topic {
        primary: "math.CO",
        secondary: &["cs.DM"],
        kind: Kind::Structure,
        keywords: &["graph theory", "graph colouring", "graph minors"],
        subjects: &["Hadwiger’s conjecture", "the chromatic number of graphs with forbidden induced subgraphs", "the Erdős–Hajnal property"],
        settings: &["", " for graphs of bounded degree", " for $K_t$-minor-free graphs"],
        claims: &[
            "every graph with no $K_t$ minor is $O(t \\log\\log t)$-colourable",
            "every triangle-free graph of maximum degree $\\Delta$ has chromatic number at most $(1+o(1))\\Delta / \\log \\Delta$",
            "every $P_5$-free graph on $n$ vertices contains a clique or an independent set of size $n^{1/2 - o(1)}$",
        ],
        techniques: &["The proof combines a density increment argument with a new lemma on connected dominating sets.", "We use the semi-random method with a careful analysis of the colour lists."],
    },
    Topic {
        primary: "math.PR",
        secondary: &["math.CO"],
        kind: Kind::Structure,
        keywords: &["random graphs", "percolation", "Markov chains"],
        subjects: &["percolation on $\\mathbb{Z}^d$", "the giant component of random graphs", "the mixing time of Glauber dynamics"],
        settings: &["", " at criticality", " on expander graphs"],
        claims: &[
            "the critical percolation probability on $\\mathbb{Z}^d$ satisfies $p_c(d) = \\frac{1}{2d} + \\frac{1}{(2d)^2} + O(d^{-3})$",
            "the giant component of $G(n, c/n)$ for $c > 1$ is an expander with high probability",
            "Glauber dynamics for proper $q$-colourings with $q \\ge 1.809 \\Delta$ mixes in $O(n \\log n)$ steps",
        ],
        techniques: &["The proof uses a lace expansion with improved diagrammatic bounds.", "We prove spectral independence by a new contraction argument for the influence matrix."],
    },
    Topic {
        primary: "math.NT",
        secondary: &["math.CO"],
        kind: Kind::Structure,
        keywords: &["additive combinatorics", "analytic number theory", "sum-product phenomena"],
        subjects: &["sets without three-term progressions", "the sum-product problem", "primes in arithmetic progressions"],
        settings: &["", " over finite fields", " in short intervals"],
        claims: &[
            "every subset of $\\{1, \\dots, N\\}$ without three-term arithmetic progressions has size at most $N \\exp(-c (\\log N)^{1/9})$",
            "every finite set $A \\subset \\mathbb{R}$ satisfies $\\max(|A+A|, |A \\cdot A|) \\ge |A|^{4/3 + 1/1000}$",
            "the number of primes $p \\le x$ with $p \\equiv a \\pmod q$ is asymptotic to $\\pi(x)/\\varphi(q)$ for $q \\le x^{1/2 + \\delta}$ and almost all $a$",
        ],
        techniques: &["The argument is a density increment on Bohr sets combined with almost-periodicity.", "The proof uses a new incidence bound for points and lines in the plane."],
    },
    Topic {
        primary: "math.OC",
        secondary: &["cs.DS"],
        kind: Kind::Algorithm,
        keywords: &["convex optimization", "linear programming", "sum of squares"],
        subjects: &["linear programming", "convex optimization with first-order methods", "sum-of-squares relaxations"],
        settings: &["", " with few constraints", " in the oracle model"],
        claims: &[
            "linear programs with $d$ variables and $n$ constraints can be solved in $\\tilde O(nd + d^{2.5})$ time",
            "accelerated gradient descent achieves error $\\varepsilon$ in $O(\\sqrt{L/\\varepsilon})$ steps without knowing $L$",
            "degree-$4$ sum-of-squares certifies the size of the largest clique in $G(n, 1/2)$ only up to $\\Omega(\\sqrt n)$",
        ],
        techniques: &["The method maintains an approximate central path with a heavy-hitter data structure.", "The lower bound constructs a pseudo-expectation by pseudo-calibration."],
    },
];

const EXTRAS: &[&str] = &[
    "This improves the previous best bound by a polynomial factor.",
    "The result is tight up to polylogarithmic factors.",
    "Previously, this was known only in special cases.",
    "We also discuss consequences for related problems.",
    "The proof is short and self-contained.",
    "This answers a question raised at a recent workshop.",
    "",
    "",
];

const OPEN_QUESTIONS: &[&str] = &[
    "Can the logarithmic factors be removed?",
    "Does the result extend to weighted instances?",
    "We do not know whether randomness is necessary.",
    "A matching lower bound would settle the question completely.",
];

const SEEKING: &[&str] = &[
    "Looking for a co-author who knows the related lower-bound literature.",
    "We would like help writing up the full proof.",
    "Looking for collaborators to run experiments.",
    "Interested in extensions to the weighted case; please get in touch.",
];

const OPEN: &[&str] = &["Happy to discuss extensions.", "Questions and comments are welcome.", ""];

const AI_NOTES: &[&str] = &[
    "An AI assistant was used to search for counterexamples in small cases.",
    "A language model suggested the key lemma; the proof was checked by the authors.",
    "Code for the experiments was written with AI assistance.",
];

pub const RETRACTION_REASONS: &[&str] = &[
    "Lemma 3 does not hold when the graph has vertices of degree one; the main result does not follow.",
    "An error in the probabilistic analysis invalidates the claimed bound.",
];

/// A generated announcement, not yet submitted.
pub struct Generated {
    pub front: FrontMatter,
    pub body: String,
    pub submitter: String,
    /// Index into the list of announcement slots (0 = most recent).
    pub slot: usize,
    /// A second version, announced at a later slot.
    pub revision: Option<(usize, FrontMatter, String)>,
    pub retract: Option<&'static str>,
    /// How many accounts mark interest.
    pub interest: usize,
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `per_slot[i]` papers for slot `i` (0 = most recent), authored by
/// `accounts` (names, with the demo sign-in accounts first).
pub fn generate(rng: &mut Rng, per_slot: &[usize], accounts: &[&str], demo: usize) -> Vec<Generated> {
    let mut titles = HashSet::new();
    let mut out = Vec::new();
    for (slot, &n) in per_slot.iter().enumerate() {
        for _ in 0..n {
            let t = rng.pick(TOPICS);
            let templates = match t.kind {
                Kind::Algorithm => ALGORITHM_TITLES,
                Kind::Bound => BOUND_TITLES,
                Kind::Structure => STRUCTURE_TITLES,
            };
            let mut title = String::new();
            for _ in 0..50 {
                let subject = format!("{}{}", rng.pick(t.subjects), rng.pick(t.settings));
                let candidate = rng.pick(templates).replace("{}", &subject);
                if titles.insert(candidate.clone()) {
                    title = candidate;
                    break;
                }
            }
            if title.is_empty() {
                continue;
            }

            // Authors: a submitter with an account, up to three more.
            // Demo identities submit about one paper in seven.
            let submitter = if rng.chance(0.15) { rng.below(demo) } else { demo + rng.below(accounts.len() - demo) };
            let mut authors = vec![Author { name: accounts[submitter].to_string() }];
            let extra = [0, 1, 1, 2, 2, 3][rng.below(6)];
            for _ in 0..extra {
                let a = if rng.chance(0.2) {
                    Author { name: rng.pick(GUESTS).to_string() }
                } else {
                    let i = if rng.chance(0.1) { rng.below(demo) } else { demo + rng.below(accounts.len() - demo) };
                    Author { name: accounts[i].to_string() }
                };
                if !authors.iter().any(|b| b.name == a.name) {
                    authors.push(a);
                }
            }
            let k = authors.len();
            authors.rotate_left(rng.below(k));

            let claim = *rng.pick(t.claims);
            let technique = *rng.pick(t.techniques);
            let extra = *rng.pick(EXTRAS);
            let abstract_ = format!("We show that {claim}. {technique} {extra}").trim_end().to_string();
            let mut body = format!("**Theorem.** {}.\n\n{technique}\n", capitalise(claim));
            if rng.chance(0.4) {
                body.push_str(&format!("\n# Open questions\n\n{}\n", rng.pick(OPEN_QUESTIONS)));
            }

            let mut keywords: Vec<String> = Vec::new();
            for _ in 0..1 + rng.below(3) {
                let k = rng.pick(t.keywords).to_string();
                if !keywords.contains(&k) {
                    keywords.push(k);
                }
            }
            let secondary = t.secondary.iter().filter(|_| rng.chance(0.5)).map(|c| c.to_string()).collect();
            // MSC2020 codes follow from the keywords (no draws, so the rest of the
            // generated data stays as it was), on mathematics announcements only.
            let mut msc: Vec<String> = Vec::new();
            if t.primary.starts_with("math.") {
                for k in &keywords {
                    if let Some((_, c)) = KEYWORD_MSC.iter().find(|(kw, _)| kw == k)
                        && !msc.iter().any(|m| m == c)
                    {
                        msc.push(c.to_string());
                    }
                }
            }

            let mut evidence = Vec::new();
            let n_ev = if rng.chance(0.45) { 1 + usize::from(rng.chance(0.25)) } else { 0 };
            for j in 0..n_ev {
                let (kind, title, url): (&str, &str, String) = match rng.below(5) {
                    0 => ("code", "Implementation", format!("https://github.com/example/demo-{}-{j}", out.len())),
                    1 => ("verification", "Independent check of the main proof", format!("https://example.org/checks/{}.pdf", out.len())),
                    2 => ("code", "Computer search for small cases", format!("https://zenodo.org/records/{}", 7_000_000 + out.len())),
                    3 => ("formal_proof", "Lean formalisation of the main theorem", format!("https://github.com/example/formal-{}", out.len())),
                    _ => ("data", "Experimental data", format!("https://zenodo.org/records/{}", 8_000_000 + out.len())),
                };
                evidence.push(Evidence { kind: kind.into(), title: title.into(), url: Some(url), commit: None, swhid: None, description: None, added: None });
            }

            if evidence.is_empty() {
                evidence.push(Evidence {
                    kind: "other".into(), title: "Proof notes".into(),
                    url: Some(format!("https://example.org/notes/{}.pdf", out.len())),
                    ..Default::default()
                });
            }

            let ai = match rng.below(20) {
                0..=10 => AiDisclosure { status: "none".into(), description: None },
                11..=16 => AiDisclosure { status: "unspecified".into(), description: None },
                _ => AiDisclosure { status: "disclosed".into(), description: Some(rng.pick(AI_NOTES).to_string()) },
            };
            let manuscript = *rng.pick(&["not_started", "not_started", "in_preparation", "in_preparation", "in_preparation", "preprint", "submitted", "published"]);
            let collab = match rng.below(12) {
                0..=5 => Collaboration { status: "closed".into(), description: None },
                6..=9 => {
                    let d = *rng.pick(OPEN);
                    Collaboration { status: "open".into(), description: (!d.is_empty()).then(|| d.to_string()) }
                }
                _ => Collaboration { status: "seeking".into(), description: Some(rng.pick(SEEKING).to_string()) },
            };

            let front = FrontMatter {
                format_version: doc::FORMAT_VERSION,
                title,
                authors,
                categories: Categories { primary: t.primary.into(), secondary },
                keywords,
                msc,
                macros: Default::default(),
                abstract_,
                bibliography: None,
                evidence,
                ai_disclosure: ai,
                manuscript: ManuscriptInfo { status: manuscript.into() },
                collaboration: collab,
                related_publications: vec![],
                additional_evidence: vec![],
            };

            let revision = (slot > 0 && rng.chance(0.08)).then(|| {
                let later = slot - 1 - rng.below(slot.min(8));
                let mut f = front.clone();
                f.abstract_ = format!("{} In this version we also treat the general case.", f.abstract_);
                let b = format!("{body}\n## General case\n\nThe argument extends with minor changes; see the revised proof sketch.\n");
                (later, f, b)
            });
            let retract = (slot > 2 && rng.chance(0.012)).then(|| *rng.pick(RETRACTION_REASONS));
            // Mostly zero or a few marks, occasionally many.
            let interest = (rng.unit().powi(3) * 14.0) as usize;

            out.push(Generated { front, body, submitter: accounts[submitter].to_string(), slot, revision, retract, interest });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_papers_are_valid() {
        let accounts = RESEARCHERS;
        let mut rng = Rng::new(7);
        let papers = generate(&mut rng, &[60, 3, 3, 3], accounts, 2);
        assert!(papers.len() >= 60);
        let math = crate::doc::render::Math::new(&Default::default());
        for p in &papers {
            let mut diags = Vec::new();
            crate::doc::render::inline_text(&math, &p.front.title, "title", &mut diags);
            crate::doc::render::inline_text(&math, &p.front.abstract_, "abstract", &mut diags);
            assert!(diags.is_empty(), "{}: {diags:?}", p.front.title);
            assert!(crate::categories::name(&p.front.categories.primary).is_some());
        }
    }
}
