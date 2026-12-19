# MyScoutee Server

The backend checks out this repository at `server/app`. The Java application is
a standalone Gradle project under `java/`. Run `./gradlew bootJar` there with
JDK 25 and the GitHub Packages credentials configured for MyScoutee Base.
The parent deployment owns Compose, operator settings and private files in
`server/secrets`. Keep credentials and local data out of this checkout.

## Native builds for 1.6.0

For local development, clone this server and `myscoutee-base` as siblings.
From this repository root, run the command for the desired language.

```sh
(cd go && CGO_ENABLED=0 go build -mod=readonly -trimpath -o build/libs/server .)
(cd rust && cargo build --locked --release)
```

In the deployment repository, `server/app` pins the server commit. Compose and
release builds provide the selected Base sources as the `server-base` Docker
build context. The deployment checkout does not contain a second Base tree.
