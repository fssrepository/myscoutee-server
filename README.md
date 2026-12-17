# MyScoutee Server

The backend checks out this repository at `server/app`. The Java application is
a standalone Gradle project under `java/`. Run `./gradlew bootJar` there with
JDK 25 and the GitHub Packages credentials configured for MyScoutee Base.
The parent deployment owns Compose, operator settings and private files in
`server/secrets`. Keep credentials and local data out of this checkout.
