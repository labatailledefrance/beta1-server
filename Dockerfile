# syntax=docker/dockerfile:1
# Serveur : construit sur l'image Rust durcie de Docker (dhi.io), exécuté sur
# l'image « static » avec glibc : ni shell, ni gestionnaire de paquets, non root.
FROM dhi.io/rust:1.100.1-debian13-dev@sha256:079a26d5c15db01a43ea2b0a2dfac2c07117f435fcebbda88652b4dfe2b75879 AS construction
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/root/.cargo/git \
    cargo build --release --locked \
 && cp target/release/beta1-server /beta1-server

FROM dhi.io/static:20250419-glibc-debian13@sha256:6cea3220809ef67a9b421b7ccd71a57b822364c8430efa4bf0ed037f7d7b5db2
COPY --from=construction /beta1-server /beta1-server
# Contenu de base : le mod « base » (F-03) ; les mods d'un opérateur arrivent par une PVC.
COPY mods /mods
ENV MODS=/mods
# Utilisateur « nonroot » de l'image de base, explicite.
USER 65532:65532
EXPOSE 7425
ENTRYPOINT ["/beta1-server"]
