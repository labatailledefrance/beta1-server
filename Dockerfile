# syntax=docker/dockerfile:1
# Serveur : construit sur l'image Rust durcie de Docker (dhi.io), exécuté sur
# l'image « static » avec glibc : ni shell, ni gestionnaire de paquets, non root.
FROM dhi.io/rust:1.100.1-debian13-dev@sha256:68e28f6689b36433d848c0ad43d9dd7e56d5e8eb36848999f680c032594f310b AS construction
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/root/.cargo/git \
    cargo build --release --locked \
 && cp target/release/beta1-server /beta1-server

FROM dhi.io/static:20250419-glibc-debian13@sha256:6bb8c68c03c10c1685f2aa349a01fec1d50c566b6feb1431f2dbefdde971f172
COPY --from=construction /beta1-server /beta1-server
# Contenu de base : le mod « base » (F-03) ; les mods d'un opérateur arrivent par une PVC.
COPY mods /mods
ENV MODS=/mods
# Utilisateur « nonroot » de l'image de base, explicite.
USER 65532:65532
EXPOSE 7425
ENTRYPOINT ["/beta1-server"]
