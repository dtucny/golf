# Contributing to GOLF

GOLF is a working draft. Nothing in it is frozen, so questions, objections and counter-proposals are all useful.

## Discussing the spec

- Open an issue for anything unclear, ambiguous or missing. Quote the section of [the spec](spec/golf-0.1.md) it concerns.
- The spec's [open questions](spec/golf-0.1.md#open-questions) are undecided on purpose. If you have a view on one, say which way you would go and why.
- Experience from implementing players, editors, subtitle renderers or broadcast graphics is especially welcome: say what broke in practice.

## Changing the spec

1. Edit `spec/golf-0.1.md`. Keep one change of substance per pull request.
2. If the change affects syntax, update `examples/` to match. The XML example in the spec must stay identical to `examples/workshop-vlog.gol`.
3. Run `scripts/check.sh` (needs `xmllint`, from `libxml2-utils` on Debian and Ubuntu).
4. In the pull request, say what changes for someone writing a `.gol` file and for someone writing a renderer.

## Style

- English spelling in prose and in names (`colourSpace`, `centre`). The format accepts American spelling as an alternative, but the spec and examples use the English form.
- State requirements plainly: what an author writes, and what a renderer does with it.
- Prefer a small, exactly defined feature over a broad one. The spec keeps its scope narrow on purpose.

## Licensing of contributions

Contributions to the specification and documentation are licensed under CC BY 4.0. Contributions of code and examples are licensed under MIT or Apache 2.0, at the user's choice. By opening a pull request you agree to license your contribution on those terms.
