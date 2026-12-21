# Rustoco

## Normal mode

```sh
cargo build --release
./target/release/rustoco
```

## Simulation

```sh
cargo build --release --features simulation
./target/release/rustoco --simulation --database .data/demo-v2.sqlite
```
