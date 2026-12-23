# Lattice User Documentation

Lattice is a local-first desktop knowledge base. You import documents and web
pages, and Lattice indexes them on your computer so you can search them by
keyword and by meaning, ask questions in a chat that cites its sources, keep a
journal, save passages as references, work through a folder of code, review Git
diffs, pull/merge requests, documents and folders with domain Lenses and inline
Edit mode, and build learning programs with flashcards.

**What to expect:**
- **Local by default.** Indexing and embeddings run on your machine. Chat uses a
  local model through a bundled llama.cpp server unless you choose another
  provider (Ollama, a llama.cpp server you run yourself, OpenAI, Anthropic or
  Google Gemini).
- **No account.** Your library, conversations and journal live in a database on
  your computer.
- **Answers with citations.** Chat answers point back to the passages they came
  from, and you can open the source from the citation.
- **Pre-release.** Lattice does not migrate data from earlier pre-release
  builds. Keep a backup or export before you update.

## Documentation Guide

1. **[Getting Started](getting-started.md)**: supported systems, installing,
   first launch and model setup, and a short first session.
2. **[User Manual](user-manual.md)**: each part of the app (Home, Search,
   Library, Journal, Chat, References, Explorer, Studio, Review — Git diffs,
   PRs/MRs, documents, folders, Lenses and inline Edit mode — and Import),
   keyboard shortcuts, settings, backup and export, and where your data is
   stored.
3. **[Advanced Features](advanced-features.md)**: deeper detail for power users.
4. **[Troubleshooting](troubleshooting.md)**: fixes for common problems.
5. **[FAQ](faq.md)**: short answers to common questions.
6. **[Error Codes](error-codes.md)**: what error messages mean.
7. **[Prepare for an interview in a day](interview-prep.md)**: Studio's
   mock interview, drill deck and study plan, step by step.

## Getting Help

1. Check the [FAQ](faq.md) and the [Troubleshooting](troubleshooting.md) guide.
2. Look at **Settings → System → Logs**, which shows recent log messages you can search
   and filter by severity.
3. Report a problem on [GitHub Issues](https://github.com/J-Reed700/lattice/issues)
   with your operating system, what you did, what happened, and any relevant
   log lines.

Developer documentation starts at the repository [README](../../README.md).

---

**New here?** Start with [Getting Started](getting-started.md).
