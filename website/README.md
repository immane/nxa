# nxa website

Static product site: plain HTML, CSS and JavaScript with no build step and no
external requests. Content follows the repository [README](../README.md) and
[measurements](../docs/measurements.md); update both when the facts change.

Preview locally:

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory website
```

Deployment: `.github/workflows/pages.yml` publishes this directory to GitHub
Pages on every push to `main` that changes `website/`. The repository's Pages
source must be set to **GitHub Actions**.
