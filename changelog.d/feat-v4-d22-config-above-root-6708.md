### Breaking

- **A config above `--root` uses its own directory for project paths.**
  For example, `packages/app/src/generated/**` excludes the same files from
  the repository root and from `--root packages/app`. Use `--explain` to see
  which globs cannot match. A shared `--config` outside the ancestor chain
  still uses the analysis root. `fallow fix` can write `ignoreExports` rules
  to an ancestor config. `fallow migrate v4` reports affected invocations
  and leaves the paths unchanged.
  (Closes [#6708](https://github.com/fallow-rs/fallow/issues/6708))
