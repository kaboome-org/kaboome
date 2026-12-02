# Contributing to Kaboome
Thank you for your interest in contributing to our project!

## Pull Requests
We welcome pull requests from anyone. To make sure your pull request is accepted, please follow these guidelines:

Before submitting a pull request, please create an issue describing the bug you found, or the feature you want to add or improve.
Fork the repository and create a branch for your changes.
Write clean and well-structured code, and include appropriate comments and documentation.
Write a descriptive and concise commit message.
Submit your pull request.

## Development
Before submitting, please make sure that:
- `cargo fmt --all` leaves no changes,
- `cargo clippy --workspace --all-targets` reports no warnings,
- `cargo test --workspace` passes,
- `npx svelte-check` in `apps/desktop` reports no errors or warnings.

Never commit Google client files (`client_secret_*.json`), keys or tokens. The `.gitignore` covers the usual
locations, but please double-check.

## Issues
If you find a bug or have a feature request, please create an issue describing the problem or desired feature. 
Please include as much detail as possible, including steps to reproduce the issue, and any relevant code or screenshots.

## Code of Conduct
Please note that we have a Code of Conduct, and that we expect all contributors to follow it. 
You can find the full text of the Code of Conduct in the CODE_OF_CONDUCT.md file.

Thank you for helping to make Kaboome better!
