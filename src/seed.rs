//! Demo data for development mode: local pilot accounts and announcements spread over the past weeks.

use std::collections::BTreeMap;

use chrono::{Duration, Utc};
use indexmap::IndexMap;
use rusqlite::{Connection, params};

use crate::announce::{self, Schedule};
use crate::config::Config;
use crate::db::{self, now};
use crate::doc::{self, AiDisclosure, Author, Categories, Collaboration, Evidence, FrontMatter, ManuscriptInfo, PaperMeta, RelatedPublication, VersionContent};
use crate::papers::{self, NewVersion};
use crate::media;

mod bulk;

/// Announcement slots covered by generated papers (about four months of weekdays).
const BULK_SLOTS: usize = 85;
/// Generated papers in the most recent announcement: more than one page.
const BULK_LATEST: usize = 55;

const BIB_QUERY: &str = r#"@article{smith2025,
  author  = {Smith, Alice and Jones, Bob},
  title   = {Query complexity of example problems},
  journal = {Journal of Example Computing},
  volume  = {12},
  number  = {3},
  pages   = {1--20},
  year    = {2025},
}

@inproceedings{doe2024,
  author    = {Doe, Jane and Roe, Richard and Poe, Edgar},
  title     = {Quantum walks and the class $\mathsf{BQP}$},
  booktitle = {Proceedings of the Example Symposium on Theory},
  pages     = {101--112},
  year      = {2024},
  url       = {https://example.org/doe2024},
}
"#;

/// Real references, for a realistic bibliography in the demo data.
const BIB_SUNFLOWER: &str = r#"@article{erdos1960,
  author  = {Erd{\H{o}}s, Paul and Rado, Richard},
  title   = {Intersection theorems for systems of sets},
  journal = {Journal of the London Mathematical Society},
  volume  = {s1-35},
  number  = {1},
  pages   = {85--90},
  year    = {1960},
  doi     = {10.1112/jlms/s1-35.1.85},
}

@article{deza1974,
  author  = {Deza, Michel},
  title   = {Solution d'un probl{\`e}me de {E}rd{\H{o}}s--{L}ov{\'a}sz},
  journal = {Journal of Combinatorial Theory, Series B},
  volume  = {16},
  number  = {2},
  pages   = {166--167},
  year    = {1974},
  doi     = {10.1016/0095-8956(74)90059-8},
}

@article{erdos1978,
  author  = {Erd{\H{o}}s, Paul and Szemer{\'e}di, Endre},
  title   = {Combinatorial properties of systems of sets},
  journal = {Journal of Combinatorial Theory, Series A},
  volume  = {24},
  number  = {3},
  pages   = {308--313},
  year    = {1978},
  doi     = {10.1016/0097-3165(78)90060-2},
}

@article{razborov1985,
  author  = {Razborov, Alexander A.},
  title   = {Lower bounds on the monotone complexity of some {B}oolean functions},
  journal = {Soviet Mathematics Doklady},
  volume  = {31},
  pages   = {354--357},
  year    = {1985},
}

@book{jukna2011,
  author    = {Jukna, Stasys},
  title     = {Extremal Combinatorics: With Applications in Computer Science},
  edition   = {2},
  series    = {Texts in Theoretical Computer Science},
  publisher = {Springer},
  year      = {2011},
  doi       = {10.1007/978-3-642-17364-6},
}

@article{alon2013,
  author  = {Alon, Noga and Shpilka, Amir and Umans, Christopher},
  title   = {On sunflowers and matrix multiplication},
  journal = {Computational Complexity},
  volume  = {22},
  number  = {2},
  pages   = {219--243},
  year    = {2013},
  doi     = {10.1007/s00037-013-0060-1},
}

@article{naslund2017,
  author        = {Naslund, Eric and Sawin, Will},
  title         = {Upper bounds for sunflower-free sets},
  journal       = {Forum of Mathematics, Sigma},
  volume        = {5},
  pages         = {e15},
  year          = {2017},
  doi           = {10.1017/fms.2017.12},
  eprint        = {1606.09575},
  archiveprefix = {arXiv},
}

@inproceedings{lovett2019,
  author    = {Lovett, Shachar and Solomon, Noam and Zhang, Jiapeng},
  title     = {From {DNF} compression to sunflower theorems via regularity},
  booktitle = {34th Computational Complexity Conference (CCC 2019)},
  series    = {LIPIcs},
  volume    = {137},
  pages     = {5:1--5:14},
  publisher = {Schloss Dagstuhl -- Leibniz-Zentrum f{\"u}r Informatik},
  year      = {2019},
  doi       = {10.4230/LIPIcs.CCC.2019.5},
}

@inproceedings{alweiss2020stoc,
  author    = {Alweiss, Ryan and Lovett, Shachar and Wu, Kewen and Zhang, Jiapeng},
  title     = {Improved bounds for the sunflower lemma},
  booktitle = {Proceedings of the 52nd Annual ACM SIGACT Symposium on Theory of Computing (STOC 2020)},
  pages     = {624--630},
  publisher = {ACM},
  year      = {2020},
  doi       = {10.1145/3357713.3384234},
}

@article{alweiss2021,
  author        = {Alweiss, Ryan and Lovett, Shachar and Wu, Kewen and Zhang, Jiapeng},
  title         = {Improved bounds for the sunflower lemma},
  journal       = {Annals of Mathematics},
  volume        = {194},
  number        = {3},
  pages         = {795--815},
  year          = {2021},
  doi           = {10.4007/annals.2021.194.3.5},
  eprint        = {1908.08483},
  archiveprefix = {arXiv},
}

@article{rao2020,
  author        = {Rao, Anup},
  title         = {Coding for sunflowers},
  journal       = {Discrete Analysis},
  pages         = {Paper No. 2},
  year          = {2020},
  doi           = {10.19086/da.11887},
  eprint        = {1909.04774},
  archiveprefix = {arXiv},
}

@misc{tao2020,
  author       = {Tao, Terence},
  title        = {The sunflower lemma via {S}hannon entropy},
  howpublished = {What's new (blog)},
  year         = {2020},
  url          = {https://terrytao.wordpress.com/2020/07/20/the-sunflower-lemma-via-shannon-entropy/},
}

@article{bell2021,
  author        = {Bell, Tolson and Chueluecha, Suchakree and Warnke, Lutz},
  title         = {Note on sunflowers},
  journal       = {Discrete Mathematics},
  volume        = {344},
  number        = {7},
  pages         = {112367},
  year          = {2021},
  doi           = {10.1016/j.disc.2021.112367},
  eprint        = {2009.09327},
  archiveprefix = {arXiv},
}

@article{frankston2021,
  author        = {Frankston, Keith and Kahn, Jeff and Narayanan, Bhargav and Park, Jinyoung},
  title         = {Thresholds versus fractional expectation-thresholds},
  journal       = {Annals of Mathematics},
  volume        = {194},
  number        = {2},
  pages         = {475--495},
  year          = {2021},
  doi           = {10.4007/annals.2021.194.2.2},
  eprint        = {1910.13433},
  archiveprefix = {arXiv},
}

@article{rao2023,
  author  = {Rao, Anup},
  title   = {Sunflowers: from soil to oil},
  journal = {Bulletin of the American Mathematical Society},
  volume  = {60},
  number  = {1},
  pages   = {29--38},
  year    = {2023},
  doi     = {10.1090/bull/1777},
}

@misc{mossel2022,
  title         = {A second moment proof of the spread lemma},
  author        = {Elchanan Mossel and Jonathan Niles-Weed and Nike Sun and Ilias Zadik},
  year          = {2022},
  eprint        = {2209.11347},
  archivePrefix = {arXiv},
  primaryClass  = {math.CO},
  url           = {https://arxiv.org/abs/2209.11347},
}

@article{DBLP:journals/corr/abs-2210-03691,
  author     = {Tolson Bell},
  title      = {The {Park-Pham} Theorem with Optimal Convergence Rate},
  journal    = {CoRR},
  volume     = {abs/2210.03691},
  year       = {2022},
  url        = {https://doi.org/10.48550/arXiv.2210.03691},
  doi        = {10.48550/ARXIV.2210.03691},
  eprinttype = {arXiv},
  eprint     = {2210.03691},
}

@article{park2024,
  author        = {Park, Jinyoung and Pham, Huy Tuan},
  title         = {A proof of the {K}ahn--{K}alai conjecture},
  journal       = {Journal of the American Mathematical Society},
  volume        = {37},
  number        = {1},
  pages         = {235--243},
  year          = {2024},
  doi           = {10.1090/jams/1028},
  eprint        = {2203.17207},
  archiveprefix = {arXiv},
}
"#;

struct Spec {
    title: &'static str,
    authors: &'static [&'static str],
    primary: &'static str,
    secondary: &'static [&'static str],
    keywords: &'static [&'static str],
    msc: &'static [&'static str],
    macros: &'static [(&'static str, &'static str)],
    abstract_: &'static str,
    body: &'static str,
    bib: &'static str,
    evidence: Vec<Evidence>,
    ai: (&'static str, Option<&'static str>),
    manuscript: &'static str,
    collab: (&'static str, Option<&'static str>),
    days_ago: i64,
    submitter: &'static str,
    /// File name and bytes of each figure (see src/seed/figures).
    figures: &'static [(&'static str, &'static [u8])],
}

fn ev(kind: &str, title: &str, url: Option<&str>, commit: Option<&str>, swhid: Option<&str>, desc: Option<&str>) -> Evidence {
    Evidence {
        kind: kind.into(),
        title: title.into(),
        url: url.map(Into::into),
        commit: commit.map(Into::into),
        swhid: swhid.map(Into::into),
        description: desc.map(Into::into),
        added: None,
    }
}

fn specs() -> Vec<Spec> {
    vec![
        Spec {
            title: "A separation in quantum query complexity",
            authors: &["Alice Example", "Bob Example"],
            primary: "cs.CC",
            secondary: &["quant-ph"],
            keywords: &["quantum query complexity", "lower bounds"],
            msc: &[],
            macros: &[("\\BQP", "\\mathsf{BQP}"), ("\\eps", "\\varepsilon"), ("\\poly", "\\operatorname{poly}"), ("\\ket", "\\left| #1 \\right\\rangle")],
            abstract_: "We establish a separation between two restricted models of quantum computation, improving the previous bound to $O(\\sqrt{n})$. The separating function is a composition of example functions, and the lower bound uses the adversary method with an explicit weight scheme.",
            body: "Building on previous work [@smith2025], we establish the following result.\n\n**Theorem 1.** There is a total function $f\\colon \\{0,1\\}^n \\to \\{0,1\\}$ such that for every $\\eps > 0$,\n\n$$Q(f) = O(\\sqrt{n}) \\quad\\text{and}\\quad R(f) = \\Omega(n^{1-\\eps}).$$\n\nThe upper bound uses a variant of the quantum walk of @doe2024. The state after $t$ steps is\n\n$$\\ket{\\psi_t} = \\sum_{x} \\alpha_x^{(t)} \\ket{x},$$\n\nand amplitude amplification gives the claimed bound.\n\n# Construction\n\n![The query circuit: Hadamards, the oracle $O_f$ and a final measurement.](figures/circuit.svg)\n\n# Discussion\n\nThe result improves upon previously known bounds [@smith2025, Thm. 4; @doe2024] and suggests several generalisations, e.g. to $\\BQP$ query separations with $\\poly(n)$ advice.\n",
            bib: BIB_QUERY,
            evidence: vec![ev(
                "formal_proof",
                "Lean formalization of Theorem 1",
                Some("https://github.com/example/query-separation/tree/4f9c2a1d0b7e6f5a4c3b2a1908f7e6d5c4b3a291"),
                None,
                Some("swh:1:dir:d198bc9d7a6bcf6db04f476d29314f157507d505"),
                None,
            )],
            ai: ("disclosed", Some("An AI assistant suggested the weight scheme in the adversary bound; all proofs were checked by the authors and in Lean.")),
            manuscript: "in_preparation",
            collab: ("seeking", Some("Looking for help simplifying the lower-bound proof and extending it to partial functions. Write to alice@example.org.")),
            days_ago: 24,
            submitter: "Alice Example",
            figures: &[("circuit.svg", include_bytes!("seed/figures/circuit.svg"))],
        },
        Spec {
            title: "Near-linear time $k$-edge-connected spanning subgraphs in planar graphs",
            authors: &["Bob Example"],
            primary: "cs.DS",
            secondary: &[],
            keywords: &["planar graphs", "connectivity", "approximation algorithms"],
            msc: &[],
            macros: &[],
            abstract_: "For every fixed $k$, we give an $O(n \\log^2 n)$-time algorithm that computes a $(1+\\varepsilon)$-approximate minimum $k$-edge-connected spanning subgraph of a planar graph on $n$ vertices.",
            body: "**Theorem.** Let $G$ be a planar graph with $n$ vertices and non-negative edge weights, and let $k \\ge 1$ and $\\varepsilon > 0$ be fixed. A $k$-edge-connected spanning subgraph of weight at most $(1+\\varepsilon)\\,\\mathrm{OPT}$ can be computed in time $O(n \\log^2 n)$.\n\n# Approach\n\n1. Compute a spanner of weight $O(\\mathrm{OPT})$ with brick decomposition.\n2. Solve the problem on each brick by dynamic programming over portals.\n3. Patch the solutions; the patching cost is charged to the spanner.\n\n| Step | Time |\n|---|---|\n| spanner | $O(n \\log n)$ |\n| bricks | $O(n \\log^2 n)$ |\n",
            bib: "",
            evidence: vec![ev("code", "Prototype implementation", Some("https://github.com/example/planar-kecss"), None, None, Some("Experiments on road networks."))],
            ai: ("none", None),
            manuscript: "in_preparation",
            collab: ("open", Some("Happy to discuss extensions to bounded-genus graphs.")),
            days_ago: 17,
            submitter: "Bob Example",
            figures: &[],
        },
        Spec {
            title: "Sunflower-free families with bounded kernels",
            authors: &["Carol Example", "Alice Example"],
            primary: "math.CO",
            secondary: &["cs.DM"],
            keywords: &["sunflowers", "extremal set theory"],
            msc: &["05D05"],
            macros: &[],
            abstract_: "We show that every family of $w$-sets without a sunflower with $p$ petals has size at most $(C p \\log w)^w$ when its kernels have bounded size, matching the best known general bounds up to the constant $C$.",
            body: "# Background\n\nA *sunflower* with $p$ petals is a family of $p$ sets whose pairwise intersections all equal a common *kernel*. The sunflower lemma of @erdos1960 states that every family of more than $w!\\,(p-1)^w$ sets of size $w$ contains a sunflower with $p$ petals, and they conjectured that $C_p^w$ sets suffice [@erdos1960]. Sunflowers are a standard tool in extremal combinatorics [@jukna2011, Ch. 6] and in complexity theory, from monotone circuit lower bounds [@razborov1985] to matrix multiplication [@alon2013] and DNF compression [@lovett2019].\n\nThe first improvement in decades, to $(\\log w)^{(1+o(1))w}$ for fixed $p$, is due to @alweiss2021 [conference version: @alweiss2020stoc]. Simplified proofs via coding and entropy arguments [@rao2020; @tao2020] led to the current best bound $O(p \\log w)^w$ [@bell2021]; see @rao2023 for a survey. The same *spread* approximation technique underlies the resolution of the expectation-threshold conjectures [@frankston2021; @park2024]; see @mossel2022 for a second-moment proof of the spread lemma and @DBLP:journals/corr/abs-2210-03691 for the optimal convergence rate. For the variant of @erdos1978, with subsets of $[n]$ and $p = 3$, the slice-rank method gives the bound $1.89^n$ [@naslund2017]. When all pairwise intersections have the same size, large families are sunflowers [@deza1974].\n\n# Main result\n\n**Theorem.** Let $\\mathcal F$ be a family of sets of size $w$ containing no sunflower with $p$ petals, and suppose every kernel has size at most $s$. Then $|\\mathcal F| \\le (C_s\\, p \\log w)^w$.\n\nThe proof combines the spread approximation method [@alweiss2021; @rao2020] with a counting argument over kernels.\n",
            bib: BIB_SUNFLOWER,
            evidence: vec![ev("code", "Exhaustive search for small cases", Some("https://zenodo.org/records/1234567"), None, None, Some("Verifies the bound for $w \\le 5$, $p \\le 4$."))],
            ai: ("none", None),
            manuscript: "submitted",
            collab: ("closed", None),
            days_ago: 12,
            submitter: "Alice Example",
            figures: &[],
        },
        Spec {
            title: "A formalised proof of the Example Lemma in Lean 4",
            authors: &["Alice Example"],
            primary: "cs.LO",
            secondary: &["math.LO"],
            keywords: &["formal verification", "Lean"],
            msc: &[],
            macros: &[],
            abstract_: "We present a complete formalisation of the Example Lemma, including the previously unpublished case of infinite index, in Lean 4 with Mathlib.",
            body: "The Example Lemma holds for all index sets $I$, including infinite ones:\n\n$$\\forall I\\, \\forall (x_i)_{i \\in I}\\colon \\quad \\sup_{i} x_i \\le \\sum_i x_i \\text{ whenever } x_i \\ge 0.$$\n\nThe formal statement is `Example.lemma_all_index` in the repository.\n",
            bib: "",
            evidence: vec![ev(
                "formal_proof",
                "Lean 4 development",
                Some("https://github.com/example/example-lemma"),
                Some("9b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c"),
                None,
                Some("Builds with Mathlib at the pinned commit."),
            )],
            ai: ("none", None),
            manuscript: "preprint",
            collab: ("closed", None),
            days_ago: 9,
            submitter: "Alice Example",
            figures: &[],
        },
        Spec {
            title: "An $O(\\log n/\\log\\log n)$-approximation for Example Steiner problems",
            authors: &["Bob Example", "Frank Example"],
            primary: "cs.DS",
            secondary: &["math.OC"],
            keywords: &["approximation algorithms", "Steiner problems"],
            msc: &[],
            macros: &[],
            abstract_: "We give a polynomial-time $O(\\log n/\\log\\log n)$-approximation for the Example Steiner problem, improving the $O(\\log n)$ bound. The key rounding step was found with AI assistance; we are looking for collaborators to help write up and simplify the analysis.",
            body: "**Theorem.** There is a randomized polynomial-time algorithm for Example Steiner with approximation ratio $O(\\log n / \\log\\log n)$.\n\n# Key lemma\n\nLet $x$ be an optimal LP solution. Rounding each variable independently with probability $\\min(1, \\alpha x_e)$ for $\\alpha = \\Theta(\\log n/\\log\\log n)$ yields a feasible solution with probability at least $1/2$.\n",
            bib: "",
            evidence: vec![ev("other", "Rounding analysis", None, None, None, Some("We checked the feasibility bound by hand for the rounding probabilities in the key lemma."))],
            ai: ("disclosed", Some("The rounding lemma was proposed by an AI system and verified by hand by the authors.")),
            manuscript: "not_started",
            collab: ("seeking", Some("We want co-authors experienced with LP rounding to help write the paper. Contact bob@example.org.")),
            days_ago: 6,
            submitter: "Bob Example",
            figures: &[],
        },
        Spec {
            title: "Mixing time of the example walk on the hypercube",
            authors: &["Alice Example"],
            primary: "math.PR",
            secondary: &[],
            keywords: &["Markov chains", "mixing time"],
            msc: &["60J10", "05C81"],
            macros: &[],
            abstract_: "We claim that the example walk on the $n$-dimensional hypercube mixes in time $\\frac{1}{2} n \\log n + O(n)$.",
            body: "**Claim.** $t_{\\mathrm{mix}}(\\varepsilon) = \\tfrac12 n \\log n + O_\\varepsilon(n)$.\n\nThe walk has cutoff: its distance to stationarity drops from near $1$ to near $0$ within $O(n)$ steps of $\\tfrac12 n \\log n$.\n\n![Distance to stationarity $d(t)$ of the lazy walk on $\\{0,1\\}^n$ started at $0$, for $n = 16, 64, 256$, against $t/(n \\ln n)$. The drop sharpens around $1/2$ as $n$ grows.](figures/cutoff.svg)\n\nThe Hamming weight of the position is itself a Markov chain, and the proof analyses it directly: once about half the coordinates have been refreshed, the weight concentrates around $n/2$.\n\n![Distribution of the Hamming weight (vertical, $0$ at the bottom to $n$ at the top) over time (horizontal, up to $n \\ln n$) for $n = 256$, each time step scaled to its maximum; darker is more likely.](figures/hamming-weight.png)\n",
            bib: "",
            evidence: vec![ev("data", "Mixing profiles", None, None, None, Some("The first figure compares the distance to stationarity for three dimensions using the transition matrix of the Hamming weight chain."))],
            ai: ("none", None),
            manuscript: "not_started",
            collab: ("closed", None),
            days_ago: 3,
            submitter: "Alice Example",
            figures: &[
                ("cutoff.svg", include_bytes!("seed/figures/cutoff.svg")),
                ("hamming-weight.png", include_bytes!("seed/figures/hamming-weight.png")),
            ],
        },
        Spec {
            title: "Tight bounds for example oblivious transfer reductions",
            authors: &["Bob Example"],
            primary: "cs.CR",
            secondary: &["cs.CC"],
            keywords: &["oblivious transfer", "reductions", "lower bounds"],
            msc: &[],
            macros: &[],
            abstract_: "Any black-box reduction of $k$ string oblivious transfers to bit oblivious transfer requires $\\Omega(k \\ell)$ calls for strings of length $\\ell$, which is tight.",
            body: "**Theorem.** Every black-box reduction from $\\binom{2}{1}\\text{-OT}^{\\ell}$ to $\\binom{2}{1}\\text{-OT}^1$ makes at least $\\ell$ calls; for $k$ instances at least $k\\ell$ calls.\n",
            bib: "",
            evidence: vec![ev("other", "Lower bound notes", Some("https://example.org/notes/transfer.pdf"), None, None, None)],
            ai: ("unspecified", None),
            manuscript: "in_preparation",
            collab: ("closed", None),
            days_ago: 2,
            submitter: "Bob Example",
            figures: &[],
        },
        Spec {
            title: "Efficient verification of example quantum states",
            authors: &["Alice Example", "Bob Example", "Dana Example"],
            primary: "quant-ph",
            secondary: &["cs.CC"],
            keywords: &["quantum verification", "property testing"],
            msc: &[],
            macros: &[("\\ket", "\\left| #1 \\right\\rangle")],
            abstract_: "We give a protocol that verifies $n$-qubit example states $\\ket{\\psi}$ to fidelity $1-\\varepsilon$ with $O(n/\\varepsilon)$ single-qubit measurements.",
            body: "**Theorem.** There is a verification protocol for example states using $O(n/\\varepsilon)$ Pauli measurements, with completeness $1$ and soundness $1-\\varepsilon$.\n\nSee also the related separation in prepaper announcements on query complexity.\n\n\n![Real part of the density matrix of the 6-qubit ring graph state, as estimated by the protocol from simulated measurements with 6% depolarising noise (red positive, blue negative). Its sign pattern is that of the ideal state.](figures/density-matrix.png)\n",
            bib: "",
            evidence: vec![ev("code", "Simulation code", Some("https://gitlab.com/example/verify-states/-/tree/1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b"), None, None, None)],
            ai: ("none", None),
            manuscript: "in_preparation",
            collab: ("open", Some("Interested in experimental collaborations.")),
            days_ago: 1,
            submitter: "Alice Example",
            figures: &[("density-matrix.png", include_bytes!("seed/figures/density-matrix.png"))],
        },
    ]
}

fn front_of(s: &Spec) -> FrontMatter {
    FrontMatter {
        format_version: doc::FORMAT_VERSION,
        title: s.title.into(),
        authors: s
            .authors
            .iter()
            .map(|n| Author { name: (*n).into() })
            .collect(),
        categories: Categories { primary: s.primary.into(), secondary: s.secondary.iter().map(|c| c.to_string()).collect() },
        keywords: s.keywords.iter().map(|k| k.to_string()).collect(),
        msc: s.msc.iter().map(|k| k.to_string()).collect(),
        macros: s.macros.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<IndexMap<_, _>>(),
        abstract_: s.abstract_.into(),
        bibliography: if s.bib.is_empty() { None } else { Some("references.bib".into()) },
        evidence: s.evidence.clone(),
        ai_disclosure: AiDisclosure { status: s.ai.0.into(), description: s.ai.1.map(Into::into) },
        manuscript: ManuscriptInfo { status: s.manuscript.into() },
        collaboration: Collaboration { status: s.collab.0.into(), description: s.collab.1.map(Into::into) },
        related_publications: vec![],
        additional_evidence: vec![],
    }
}

fn content_of(f: &FrontMatter, body: &str, bib: &str) -> VersionContent {
    VersionContent {
        title: f.title.clone(),
        authors: f.authors.clone(),
        abstract_: f.abstract_.clone(),
        body: body.into(),
        evidence: f.evidence.clone(),
        ai_disclosure: f.ai_disclosure.clone(),
        macros: f.macros.clone(),
        bib: bib.into(),
    }
}

fn user_id(c: &Connection, name: &str) -> rusqlite::Result<i64> {
    c.query_row("SELECT id FROM users WHERE name = ?1", [name], |r| r.get(0))
}

fn submit_spec(c: &Connection, s: &Spec, paper_id: Option<i64>, front: &FrontMatter, body: &str) -> anyhow::Result<i64> {
    submit_front(c, s.submitter, paper_id, front, body, s.bib, s.figures)
}

fn submit_front(
    c: &Connection,
    submitter: &str,
    paper_id: Option<i64>,
    front: &FrontMatter,
    body: &str,
    bib: &str,
    files: &[(&str, &[u8])],
) -> anyhow::Result<i64> {
    let mut figures = Vec::new();
    for (name, bytes) in files {
        let p = media::process(bytes, 1 << 20).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        let hash = crate::util::sha256_hex(&p.data);
        c.execute(
            "INSERT OR IGNORE INTO blobs (hash, mime, size, width, height, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![hash, p.mime, p.data.len() as i64, p.width, p.height, p.data, now()],
        )?;
        figures.push((name.to_string(), hash));
    }
    let source = doc::yaml::emit_source(front, body);
    let content = content_of(front, body, bib);
    let submitter = user_id(c, submitter)?;
    let outcome = papers::submit(
        c,
        submitter,
        paper_id,
        &NewVersion { content: &content, source: &source, figures: &figures },
        PaperMeta::from_front(front),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(match outcome {
        papers::SubmitOutcome::Created { paper_id } | papers::SubmitOutcome::Versioned { paper_id } | papers::SubmitOutcome::MetaOnly { paper_id } => paper_id,
    })
}

pub const DEMO_PASSWORD: &str = "prepaper-demo";
const DEMO_ACCOUNTS: &[(&str, &str)] = &[
    ("alice", "Alice Example"),
    ("bob", "Bob Example"),
    ("carol", "Carol Example"),
    ("dan", "Dan Example"),
];

fn seed_accounts(tx: &rusqlite::Transaction<'_>, t0: i64, _cfg: &Config) -> anyhow::Result<()> {
    for (i, (username, name)) in DEMO_ACCOUNTS.iter().enumerate() {
        let token = crate::local_accounts::issue_invite(tx, None, t0)?;
        let (uid, _) = crate::local_accounts::register(
            tx, &crate::local_accounts::secret_hash(&token), username, name,
            Some(&crate::local_accounts::password_hash(DEMO_PASSWORD)), t0,
        )?;
        if i == 0 {
            tx.execute("UPDATE users SET is_admin = 1 WHERE id = ?1", [uid])?;
            tx.execute("UPDATE local_accounts SET can_invite = 1 WHERE user_id = ?1", [uid])?;
        }
    }
    Ok(())
}

/// Add a receipt once to the seeded revision, including in existing demos.
/// Remember the choice so removing the receipt survives a restart.
pub fn timestamp_example(conn: &mut Connection) -> anyhow::Result<()> {
    let tx = db::write_tx(conn)?;
    if db::meta_get(&tx, "demo_data")?.is_none() || db::meta_get(&tx, "mock_timestamps")?.is_some() {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO timestamps(version_id)
         SELECT id FROM paper_versions WHERE title = ?1 AND submitter_name = ?2
         AND version = 2 AND announced_at IS NOT NULL ORDER BY id LIMIT 1",
        params!["A separation in quantum query complexity", "Alice Example"],
    )?;
    db::meta_set(&tx, "mock_timestamps", "1")?;
    tx.commit()?;
    Ok(())
}

/// Seed demo data if the database has no users yet.
pub fn seed_if_empty(conn: &mut Connection, cfg: &Config) -> anyhow::Result<bool> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
    if n > 0 {
        return Ok(false);
    }
    let schedule = Schedule::parse(&cfg.announce)?;
    let t0 = now();
    {
        let tx = db::write_tx(conn)?;
        seed_accounts(&tx, t0, cfg)?;
        // Researchers who author most of the generated announcements.
        for name in bulk::RESEARCHERS {
            tx.execute(
                "INSERT INTO users (name, created_at, endorsed_at) VALUES (?1, ?2, ?2)",
                params![name, t0 - 200 * 86400],
            )?;
        }
        db::meta_set(&tx, "demo_data", "1")?;
        tx.commit()?;
    }

    // Announcement slots, most recent first, and the generated papers in them.
    let mut slots = Vec::with_capacity(BULK_SLOTS);
    let mut t = Utc::now() - Duration::days(1);
    while slots.len() < BULK_SLOTS {
        let Some(s) = schedule.last_at_or_before(t) else { break };
        slots.push(s.timestamp());
        t = s - Duration::seconds(1);
    }
    let mut rng = bulk::Rng::new(0x5eed);
    let per_slot: Vec<usize> = (0..slots.len()).map(|i| if i == 0 { BULK_LATEST } else { *rng.pick(&[0, 1, 2, 2, 3, 3, 4, 5]) }).collect();
    let accounts: Vec<&str> = DEMO_ACCOUNTS.iter().map(|(_, name)| *name).chain(bulk::RESEARCHERS.iter().copied()).collect();
    let generated = bulk::generate(&mut rng, &per_slot, &accounts, DEMO_ACCOUNTS.len());

    #[derive(Default)]
    struct Due {
        specs: Vec<usize>,
        new: Vec<usize>,
        revised: Vec<usize>,
    }
    let specs = specs();
    let mut due: BTreeMap<i64, Due> = BTreeMap::new();
    for (i, s) in specs.iter().enumerate() {
        let slot = schedule
            .last_at_or_before(Utc::now() - Duration::days(s.days_ago))
            .unwrap_or_else(|| Utc::now() - Duration::days(s.days_ago))
            .timestamp();
        due.entry(slot).or_default().specs.push(i);
    }
    for (i, g) in generated.iter().enumerate() {
        due.entry(slots[g.slot]).or_default().new.push(i);
        if let Some((later, ..)) = &g.revision {
            due.entry(slots[*later]).or_default().revised.push(i);
        }
    }

    // Submit and announce slot by slot, oldest first. Handcrafted papers are
    // submitted last in their slot, so they come first in date order.
    let mut ids = vec![0; specs.len()];
    let mut gen_ids = vec![0; generated.len()];
    for (slot, d) in &due {
        let tx = db::write_tx(conn)?;
        for (j, &i) in d.new.iter().enumerate() {
            let g = &generated[i];
            let pid = submit_front(&tx, &g.submitter, None, &g.front, &g.body, "", &[])?;
            let at = slot - 20 * 3600 + 600 * j as i64;
            tx.execute("UPDATE paper_versions SET submitted_at = ?2 WHERE paper_id = ?1", params![pid, at])?;
            tx.execute("UPDATE papers SET created_at = ?2 WHERE id = ?1", params![pid, at])?;
            gen_ids[i] = pid;
        }
        for &i in &d.revised {
            let g = &generated[i];
            let (_, front, body) = g.revision.as_ref().unwrap();
            submit_front(&tx, &g.submitter, Some(gen_ids[i]), front, body, "", &[])?;
            tx.execute("UPDATE paper_versions SET submitted_at = ?2 WHERE paper_id = ?1 AND announced_at IS NULL", params![gen_ids[i], slot - 6 * 3600])?;
        }
        for &i in &d.specs {
            let s = &specs[i];
            let pid = submit_spec(&tx, s, None, &front_of(s), s.body)?;
            tx.execute("UPDATE paper_versions SET submitted_at = ?2 WHERE paper_id = ?1", params![pid, slot - 5 * 3600])?;
            tx.execute("UPDATE papers SET created_at = ?2 WHERE id = ?1", params![pid, slot - 5 * 3600])?;
            ids[i] = pid;
        }
        tx.commit()?;
        announce::run(conn, *slot, *slot, false)?;
    }

    // A revision of the first announcement.
    {
        let s = &specs[0];
        let mut front = front_of(s);
        front.abstract_ = format!("{} We also show the bound is tight for this family.", s.abstract_);
        let body = format!("{}\n# Tightness\n\nThe bound $Q(f) = O(\\sqrt n)$ is tight up to constants for the composed family.\n", s.body);
        let tx = db::write_tx(conn)?;
        submit_spec(&tx, s, Some(ids[0]), &front, &body)?;
        let slot = schedule.last_at_or_before(Utc::now() - Duration::days(4)).unwrap().timestamp();
        tx.execute("UPDATE paper_versions SET submitted_at = ?2 WHERE paper_id = ?1 AND announced_at IS NULL", params![ids[0], slot - 3600])?;
        tx.commit()?;
        announce::run(conn, slot, slot, false)?;
    }

    let tx = db::write_tx(conn)?;
    // Additional evidence and a related publication added after announcement.
    let mut meta = papers::load(&tx, ids[3])?.unwrap().meta;
    let old = meta.clone();
    meta.additional_evidence.push(Evidence {
        kind: "verification".into(),
        title: "Independent check of the formal proof".into(),
        url: Some("https://example.org/verification-report".into()),
        commit: None,
        swhid: None,
        description: Some("Re-checked by an independent verification service.".into()),
        added: None,
    });
    meta.manuscript_status = "preprint".into();
    meta.related_publications.push(RelatedPublication {
        kind: "preprint".into(),
        citation: "A. Example. The Example Lemma, formally. Preprint, 2026.".into(),
        url: Some("https://example.org/example-lemma.pdf".into()),
        identifier: None,
    });
    for (k, d) in papers::meta_changes(&old, &mut meta) {
        papers::add_event(&tx, ids[3], k, &d, now() - 86400)?;
    }
    papers::save_meta(&tx, ids[3], &meta)?;
    papers::update_fts(&tx, ids[3])?;

    // A retraction.
    tx.execute(
        "UPDATE papers SET state = 'retracted', retracted_at = ?2, retraction_reason = ?3 WHERE id = ?1",
        params![ids[5], now() - 3600 * 20, "The coupling argument in Step 2 is incorrect; the claimed bound does not follow."],
    )?;
    papers::add_event(&tx, ids[5], "retracted", "", now() - 3600 * 20)?;

    // Interest marks.
    let interests: &[(usize, &[&str])] = &[
        (0, &["Bob Example", "Carol Example", "Dan Example"]),
        (1, &["Alice Example"]),
        (4, &["Alice Example", "Carol Example", "Dan Example"]),
        (6, &["Carol Example"]),
        (7, &["Dan Example", "Carol Example"]),
    ];
    for (i, who) in interests {
        for o in *who {
            tx.execute(
                "INSERT OR IGNORE INTO interests (user_id, paper_id, created_at) VALUES (?1, ?2, ?3)",
                params![user_id(&tx, o)?, ids[*i], now() - 86400],
            )?;
        }
    }
    for (g, &pid) in generated.iter().zip(&gen_ids) {
        let announced = slots[g.slot];
        if let Some(reason) = g.retract {
            let at = (announced + 3 * 86400).min(now() - 3600);
            tx.execute(
                "UPDATE papers SET state = 'retracted', retracted_at = ?2, retraction_reason = ?3 WHERE id = ?1",
                params![pid, at, reason],
            )?;
            papers::add_event(&tx, pid, "retracted", "", at)?;
        }
        let mut order: Vec<usize> = (0..accounts.len()).collect();
        for j in (1..order.len()).rev() {
            order.swap(j, rng.below(j + 1));
        }
        let readers = order
            .iter()
            .map(|&k| accounts[k])
            .filter(|name| !g.front.authors.iter().any(|a| a.name == *name))
            .take(g.interest);
        for name in readers {
            let at = (announced + 3600 * (1 + rng.below(72)) as i64).min(now());
            tx.execute(
                "INSERT OR IGNORE INTO interests (user_id, paper_id, created_at) VALUES (?1, ?2, ?3)",
                params![user_id(&tx, name)?, pid, at],
            )?;
        }
    }
    tx.commit()?;

    // A submission waiting for the next announcement.
    let pending = Spec {
        title: "Faster dynamic connectivity via example sketches",
        authors: &["Bob Example"],
        primary: "cs.DS",
        secondary: &[],
        keywords: &["dynamic graphs", "sketching"],
        msc: &[],
        macros: &[],
        abstract_: "We maintain connectivity under edge insertions and deletions in $O(\\log^2 n)$ worst-case time per update using linear sketches.",
        body: "**Theorem.** Fully dynamic connectivity with $O(\\log^2 n)$ worst-case update time and $O(\\log n/\\log\\log n)$ query time.\n",
        bib: "",
        evidence: vec![ev("code", "Sketch implementation", Some("https://example.org/code/connectivity"), None, None, None)],
        ai: ("none", None),
        manuscript: "in_preparation",
        collab: ("open", Some("Open to discussing lower bounds.")),
        days_ago: 0,
        submitter: "Bob Example",
        figures: &[],
    };
    let tx = db::write_tx(conn)?;
    submit_spec(&tx, &pending, None, &front_of(&pending), pending.body)?;
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::render::Math;

    #[test]
    fn sunflower_bibliography_parses() {
        let b = crate::doc::bib::parse(BIB_SUNFLOWER, &Math::new(&IndexMap::new()));
        assert!(b.diags.is_empty(), "{:?}", b.diags);
        let labels: Vec<&str> = b.entries.values().map(|e| e.label.as_str()).collect();
        assert_eq!(
            labels,
            ["ER60", "Dez74", "ES78", "Raz85", "Juk11", "ASU13", "NS17", "LSZ19", "ALW+20", "ALW+21", "Rao20", "Tao20", "BCW21", "FKN+21", "Rao23", "MNS+22", "Bel22", "PP24"]
        );
        assert!(b.entries["erdos1960"].html.contains("Erdős"), "{}", b.entries["erdos1960"].html);
        assert!(b.entries["deza1974"].html.contains("problème de Erdős–Lovász"), "{}", b.entries["deza1974"].html);
        assert!(b.entries["jukna2011"].html.contains("2nd ed., Texts in Theoretical Computer Science, Springer"), "{}", b.entries["jukna2011"].html);
        assert!(b.entries["lovett2019"].html.contains("LIPIcs\u{a0}137, pp.\u{a0}5:1–5:14"), "{}", b.entries["lovett2019"].html);
        assert!(b.entries["naslund2017"].html.contains("5, e15, 2017"), "{}", b.entries["naslund2017"].html);
        let m = &b.entries["mossel2022"].html;
        assert!(m.contains("arXiv:2209.11347</a> [math.CO]") && !m.contains(">link<"), "{m}");
        let d = &b.entries["DBLP:journals/corr/abs-2210-03691"].html;
        assert!(d.contains("CoRR</i>, abs/2210.03691") && d.contains("arXiv:2210.03691") && !d.contains("doi:") && !d.contains(">link<"), "{d}");
        assert!(b.entries["rao2020"].html.contains("Discrete Analysis</i>, Paper No. 2, 2020"), "{}", b.entries["rao2020"].html);
    }
}
