#!/bin/sh
# In the petclinic env: Java 21 from Debian, then the Maven tests (Testcontainers MySQL,
# Spring Boot's compose support for Postgres).
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq openjdk-21-jdk-headless >/dev/null 2>&1
cd /workspace || exit 1
t0=$(date +%s)
./mvnw -B test > /tmp/mvn.log 2>&1; echo "exit=$?"
grep -E "Tests run:.*(MySql|Postgres)|Tests run: [0-9]+, Failures: [0-9]+, Errors: [0-9]+, Skipped: [0-9]+$|FAIL" /tmp/mvn.log | tail -6
echo "mvn $(( $(date +%s) - t0 ))s"
