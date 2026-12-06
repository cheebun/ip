# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0](https://github.com/cheebun/ip/compare/v0.1.0...v0.2.0) (2026-12-06)


### Features

* add helm chart ([e8b9316](https://github.com/cheebun/ip/commit/e8b93166f14cd58eea8e3c28773bef914953bbff))

## [0.1.0](https://github.com/cheebun/ip/releases/tag/v0.1.0) - 2026-12-04

### Added

- accept PROXY protocol from trusted peers
- resolve client ip through the trusted proxy chain
- add PROXY protocol v1/v2 parser
- add trusted proxy list with private and cloudflare keywords
- init ip service

### Fixed

- reject unsupported PROXY v2 address families
- cap graceful shutdown at 10s
- close idle connections after 30s
- reject ipv4-mapped entries in trusted proxies

### Other

- sync spec and readme with runtime limits
- do not persist checkout credentials
- release with release-plz and publish multi-platform image
- mark task 9 done
- qualify X-Real-IP in the proxy requirements
- warn about X-Real-IP-only nginx setups and default Cloudflare trust
- write README with proxy setup guides
- mark tasks 3, 4 and 6 done
- set license copyright holder to cheerlon
- build and smoke-test the image on 6 platforms
- Initial commit
