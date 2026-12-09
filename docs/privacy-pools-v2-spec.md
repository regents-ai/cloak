# Privacy Pools v2 Compatibility Record, Custody Model & Transport Boundary (Phase 0)

> **Status:** Phase 0 frozen compatibility record & verified transport/custody spike (`feat/privacy-pools-v2-phase0`). Strictly dev-gated (`-DCLOAK_SHIELDED_WALLET_DEV`, zero production symbols, zero worker/SDK/ZK artifacts in shipped `Cloak.app`, enforced by `scripts/verify_prod_exclusion.py`).
>
> **Verification Date:** 2026-12-06 (all package hashes, contract proxies/implementations, verifier codehashes, ASP feeds, and relayer `/v1/details` payloads read live from npm, Sepolia, Base, and Ethereum Mainnet).

---

## 1. Frozen Upstream SDK & Circuit Artifact Compatibility Record

### 1.1 Pinned Public npm Package

| Field | Frozen Value |
| --- | --- |
| **Package** | `@0xbow/privacy-pools-v2-sdk` (public npm; replaces pre-release `@privacy-pools-v2/sdk`) |
| **Exact Version** | `1.1.0` (strict exact pin — no `^`/`~` ranges; locked in `wallet/privacy-pools-worker/package-lock.json`) |
| **npm Integrity (SRI)** | `sha512-m3cgzdTVF17Lx+cxPTIterqsI+ptT125c5Ate8fTOLSzFQYyUepVZ5wWZR4dmMCsItp9Te6E4SzaDzm0XUfcNA==` |
| **Tarball SHA-256** | `eaac81534cbb89e91bace0f08f0e5944648773d009f6a22c8c74372cc9b3a9f2` |
| **Tarball Shasum (SHA-1)** | `2711d20ba0d55f2568596e4dcbc1d7fa918cb614` |
| **Source Commit (`gitHead`)** | `b0b9917d1484dc77ae31f2b51dc12407cd64696f` (`github.com/0xbow-io/privacy-pools-v2-monorepo`, `packages/evm-sdk`) |
| **License & Isolation Note** | SDK is `MIT`; runtime dependencies include `snarkjs@0.7.5` and `circomlibjs@0.1.7` (`GPL-3.0`). Keeping the worker strictly out-of-process and dev-gated preserves production licensing and bundle cleanliness. |
| **EIP-712 Derivation Constants** | `APP_IDENTIFIER = "TODO-privacy-pools-v2"`, `ROOT_DERIVATION_INFO = "Standardized-Secret-Derivation-v1-Root"`, `APP_DERIVATION_INFO = "Standardized-Secret-Derivation-v1-App"` |

### 1.2 Pinned Trusted-Setup Ceremony Circuit Manifest (`DEFAULT_CIRCUIT_MANIFEST` — 27 Circuits)

Every circuit artifact (`.wasm`, `.zkey`, `vkey`) is downloaded strictly through Cloak's Rust host broker (`pp_artifact` role over isolated Tor) and verified against these exact SHA-256 digests before reaching the local Groth16 prover:

| Circuit | WASM CID | WASM SHA-256 | Proving Key (`.zkey`) CID | Proving Key SHA-256 | Verification Key CID | Verification Key SHA-256 |
| --- | --- | --- | --- | --- | --- | --- |
| `deposit` | `QmbFwUiZywpkCd9AYr3xiVJN2K99ma7raz5FvAS8A8j8DD` | `833e7b3c44a900a95496009a36284e11f57ba0385fab6b63f92075750817550a` | `QmRmMxXerqWixoVcsGzW8ighGLWv65ZMHVeuwYFURaHT78` | `e6fb5283c7b7511b0422a773d9f054925969e47e8ddf55a6b38b590c951a73a4` | `QmexBLo5WKqq7KZAkGKHwjpFANYU74GBniPcjtShuc2nAp` | `923f71ca381d6f8ee07c18807f738c4b2617494388efc4b1f914c3253f01da86` |
| `ragequit` | `QmfJSLSutPLJgRbtmothHAn3jFpKmXUwFnAdjecCEmJFQz` | `95108046f922d9cb08a1d4e42c88708af03233551a5e13a7118d7a6eff5d31c4` | `QmS2Xus45NU3opv29DphTkNzEavqQpVjtTNJxcXXm41zyW` | `044abe871b1b79fecb6b4ca6128d08a142d7ce8665f439032953bae92f6ab076` | `QmYVyUcHm4YDKNPF8Lxa3JXvaFup9ktqdLRPvCqUmtEmaP` | `ea987f112952f0eda4acd5cfe76ea6a3e8114467b1159207b1aedd8b1c631913` |
| `transact_1x1` | `QmYLFBpsJzeKXDfxcKdwz4rrhZTDoWiYyHNkDyreFrFrau` | `bd13ab4130320f095cdee83b42e27877fc6c17f18be3fbdfc55436d33689d262` | `QmVhz51m6PnfCAo4mi9ufbh9Vp9hx8UZhjbQ8eDrxVg5m4` | `e92ad88f417c034f073580658839b64fdd1ad3c89a86a9faa926728f80351121` | `QmR8E16n7fcfuGoi7JKdiX1kg2GB65Dy4fgwkybqFJJ7QV` | `6541ab63bd3859452637989aabfc62949b94952bcdc9dd70ef1d38a4e838c155` |
| `transact_1x2` | `QmYmzdZR25VGfXnfsKY3tjm4ymjbCt67pgnhdqDBDwvxPR` | `71ffcdc53e5808c89ebf735ef45d0ffabfce9e6f640d565adc4f02e36ad1a72e` | `QmTQbU7YjFsTm1CjJdWDnYWAbJM7iTAoXf8t1Fc7nMxfyz` | `996b738388d50b8e85fa1c84b0733ac70ad3c2f320e226037d91ad8c8bf1335f` | `QmTKP8kLbyM1go6AWZpsdJRpVry9mKKYcqG4c7XMG6DvzV` | `9d272d508ac04695a99cd89fa93e5fcc979fb8ad9a8db919ea28afd3de7e277e` |
| `transact_1x3` | `QmWQb92RQwmycPnfF1zGREU5Ss6N1wEx1e3nm47vioNcqB` | `730ae4756ba37489137ac82e117e1169f6cc8137a17f4733c779dddc69de1158` | `QmW2YpyqeKXbkqCVyS8f3wAeshnqKxq1XxPJHdrksCGAdL` | `6e6e697f672a35770d2d9f49588bc841b943ff7c10a6afed07b6627d5f62fd3f` | `QmVeuBvkJiF2AwRGhLyrpCKpSjWvfDzkyxei6cLwCUneC1` | `f755f07f5e281e04bb16214b7ad0a8ddb8cf4fb0bf18093ad97962bdab38614e` |
| `transact_1x4` | `QmS3DpwFrttLtbHzW995ifAgeXiuL2QHzABE9v8DZ7FG1v` | `9da4a23f8fdf1bd22db6f2a06ee3b26d6058451eecf0fba99707df14bd7d5d4f` | `Qmc5fQTHPxVAwVgsSHiuh25kXwJk285zfYfACCd2T7B4EQ` | `5ddee0a56c6ffc09c3f1f4ac4be78fe54b5c2b626a922eaec14e848558f91542` | `QmT4Xw2JNpuSNkM6vQwjp6CP2C7pVMAeYVDDAgmrtc2ray` | `68aba7cc58d9012d2fb61d6db6c2f31577996e204c334ace0a9893f48697fbdb` |
| `transact_1x5` | `QmNwpbM9sX62pTLRrZnvBvRmjos57dm6ZGqkVLdXdqQW9v` | `d18ce1511bc8a3e80229381e7b3b2f226106fc044579b2460a3bf2d4dcfe415e` | `QmbsGaDybtK7HjpWBsw9oqU6YJT227Jr1RdzBGd3fPLyFY` | `eeb45b1fd355d87a4975341b70982f993215370efec45c8b13bb065c6d9145c1` | `QmaUtxNuVYYa49AajJiN68mkJCxY9ijnoDWxJJnbnkhc5T` | `d6cf1310f5de3c90735de976f3fe07f8e22d435043fe68aab80cef822b8f6b09` |
| `transact_2x1` | `QmUYpWth4Mu9LTziML5sqFpVixkWAYbricd6o5Xid1ksrW` | `a1fa16ad0824fe40df716e8bfd0716effad68dcb1ce81f108db596e6a752f15c` | `QmeCef49sMXqzfdExP8QTvRKq53ot2rqtsETHgpDUQ2x9Y` | `3afe537fd4762cb6957f1c8532049879a4f29ed7c54ef893a8299dabf68d9ea5` | `Qmb7zFqVjfjuSHKUVo4Mm8diJKy8Dk9e4JWkXcuCToVP7h` | `eac99f1b7cdf1ee7949a6288151278565af02ee14cec10f0f16ed9aa59302781` |
| `transact_2x2` | `QmZCCa4bMxB4XesiRQ8Nnxz3PHCdqR9wB14NYz1aaoGmGt` | `578a1241233edffba81ca58c2fd0af48aa6434bd5a667caf02a5e3393a1b3664` | `QmYCFMhu3quTe6PX18Pq2S8ZAGURRZzGXKDxz4Th38LykM` | `2083cba8cbeba5eb56756331fc01ce1849ebbec7bc64aaeb7a58a7417264f391` | `QmeDfZrJd6NSmEDHrdwZ5cBu7zeKRAo6XWTd4kDsZC33Nv` | `71f00aab9752367a94373831c17e8227dd538dfb1bbc3226d5fa0359746a0f32` |
| `transact_2x3` | `QmcoUX2PMzpjE5DEWhMcnfvAZ9tyJVH7RYMkZC6Sf1cSib` | `54b9f706c15eb91ea8b2012c6ebac1eb6b4e1a4ff8ce299d039aaeda57e52ff5` | `QmdUrhriVhDnHdLAUDML4rGsu8TvDaf2Xb8GQzKqK5JLRS` | `b22cc9171ce8c86b00aa95d095c4ed9eb9d5a97df1e2c2d5ee3257b37946b28f` | `QmYorUejzEgDhugzHjGm92XyKGuvdMPaDyeXnVqgF8yEPk` | `41fba209a25f2884d7fa998f4657276206cd7ce07cb5cf2ac39a9b690fae4586` |
| `transact_2x4` | `QmWmTFCKyTNKkZB9FJBUBsysQkpwWzYFpXZrbLu2takMFG` | `fe2ae55994b8cca10f27d821ca9551507351cac6960c435e6cca9d643df6a749` | `QmZrPhRd6hVxnVSZDLDzZj8k4NvcmnCZ96RrAr6Nny7G8i` | `b816f6391e06595e714840d66f59a8757541f7eb3160fc92e78275ffad544ccd` | `Qmbwf2KRB3SoiPXdB8D5omJPfNmy6Bsyy5RhioS63u6Zk9` | `801a32a20f19315ecc070e56ff0f8c7ea3afecb95ab16efecbfa9e71a86e0301` |
| `transact_2x5` | `QmQJdT6WVZjGopELtWZKXNSEzSBgNizPjMh9dG4FysN3CJ` | `c3e4aab1bc435fd6a4dbbd18c4f26a38efba01412e1f8e675aa2d6ba82fc62ce` | `QmabGqZTmVvGV6entdW1aSBaEbZY2xGr8xr3UqHuLsMB2V` | `259a99de8620a1020680a3eb501b9f2c489cd2a6a0abff0d68967eb76ce937f0` | `Qmb5Vo4WNYbaPPNgQjue9PB7qvvu56n6ZesHKZTPUnGP8M` | `593167b2c4eac43b237f6ee9814e7ebe5e02ff91fe9002b3bda84c5e0a0f51e1` |
| `transact_3x1` | `QmNvWa2CbCwETuCn8nJhGTYuV23X5P6D1HjHKvZsNH6c1c` | `eac116e10e378f20d5e21d2bba6cd202e0a74706be3a21582b7681b9d197bc63` | `QmYfmRZdGJN9N9cKNUnGf8a22sQJSXwqNoA1gE2T2gNCSM` | `cb03d64333509767bf1a7cff131e2d790f15afe9dfd74e942398e451d24f754e` | `QmXP97NKYEbGS7wsfW7RoFoz9tPXhSipAfpqLHai8XBxdF` | `01d1c8b0bd42e549d3f726a722056e1d3339b992fd52dd1acdf99fe1794fe8c6` |
| `transact_3x2` | `QmQc3n5zGPHZGq3nCqPd94QChQFam86GcfEj7ojWmH8p1X` | `6b195b1419c9ff97e66958d694c0441aa4a9d44afa09bccb43ed1a6a5addcbfa` | `QmcAWBCRPPXWxQvgoSqgCDSJmD7w9sSAXBjmVdTyTheyQS` | `e342328a03523b693462d75e96de5da6ddf8094940007a09ab38ca394540e707` | `QmWEfP1AgvqnmDcxyXBjtXGxMrkxiv3MHdurwZ5rPY5ccL` | `068fd751e29d2377b81dab01f0db806162109d5f9a998cbe152140ba8a2a81a0` |
| `transact_3x3` | `Qmcw59WSBfL3spdia8cyX5QhFJCjW8rPpHPkNQryCSuVhz` | `2d4fb8533f62944433ebb58063172ee112580f419291b222037ec7c4e8542552` | `QmSoBcJJ7kKrCgw7NrX8vy7jAQL1nJ3rLzEbwD7CcPx6Tq` | `e1d7ce07915fad1d8d6562ef166a2fce981bdf211827a81f2ba3e029f7b01268` | `QmXXZjQ6VNTgJXCd3ZqrokVzbtPENkgBGXT7wFiefeUXXH` | `c221a2f3744780cb1222f5cdbedb753fbf5db07d6409bef87898afb084d8a56c` |
| `transact_3x4` | `QmboCMo6BrSDWcpAPWnZCW2aj25y4eKRwQbM3h7zf4CZi9` | `66e48b0228c1c54ce720b9b2cf8ec0ac0c8ce877fc4806323e58c7b6bfff23fd` | `QmfMMujRmXHG9ikRxSmyzox6nPnMWogZ3FbCCy9tvWzNYF` | `83475261ec0e8125651e3672491d27318cec1db42cadce4cb2db7ab6b907fdc3` | `Qmai6EEyDKBhkFpdY3LSm4j6i5qZaPDA3jNWzAY1FBYNpW` | `44be2e4bcd75a58ac3284100230ef6ff847850fa2203141e43b81035539b6e4a` |
| `transact_3x5` | `QmQZiYCCNEBD7KfHdChDt8ynMEsppi3SiM5ARiZqdca6aM` | `6f9dad7ebae38dec783bea9a9bd30059739a9cbce0591a3699d4415f2b723927` | `QmV8AfbDesiyAv3X8Bd5JqE4Z6k5DJhCpHo5cL8eXHgdmV` | `f1816f47842fa384592241e962a46f3938ff8fb931c42b6c5a1021d4ff1481ab` | `QmPKBJtvSkhBUmYAN8dfQsLniQ9uuPe59JA5MzjwVJiT4D` | `cfa1576df1f77684f518577db62413be57dd03b3eb37bef2f92a7ded77e5daa2` |
| `transact_4x1` | `QmPUqbuZfj23dDNH8PEF5kT3Fkr4yrzEhF7vZf6Jt5ryj3` | `750789200ed6a56222cf99c80af9ddccaa76081745375a008b0daa7f93345ac1` | `QmZnShNsfCRZU6eUT1hUX7NGm5u7zdcsvaM74BDH1pFb8M` | `6c9a5eaea3f44de8a16de1436839721c3c1a3f92c5746719a6e1d0bf27b7fed8` | `QmTZVU8RbEXdaEWDQZedCGUFSY6fPCmfgX5d7bunWFsi4B` | `123bd5234fe613b531e4c2a394f7c88f609139ed029817dec51b3dfef6cc1e0b` |
| `transact_4x2` | `Qme6URSD5ndGEN7ApHyPzqAk9sh2Xn1DLq67aarVjmTACN` | `04aa1d270a361fbc7dc97d67204ec661599a70b9306739ae4b242a2b7e1cf086` | `QmbWh2k1EWzVG4x5gF23BgHJeuH1PG9aE5eZgCAw4FY6ka` | `211675e1dd535fd03e4ae923a13b186c28c2ba60fb1a1b502203979fc863e1cd` | `QmSfAAH6sbm6dyzEDYBwD7KtAZPRwZQu2it5Sx8er4MMdu` | `4207b3a6f096525413ddfce137fa0dfc1779af89ddd881fa9d474aea7608345b` |
| `transact_4x3` | `QmP3QzYZL1sWeZdPz8xSkSTvEhBF9mNZL1qs5jAXM3pjD4` | `34e52ec95243118e558985eb6e671f0c03cac2feac517125f7a12eb3c85f5b37` | `QmS35LsYWxYKYdjpU6XeWTddMJ9CJ4cqRm4HizXg13NuDu` | `a9427d68a67b55a9d81c071fea3ffc52bafe4d2eadda0250c20708ab9db405d2` | `QmZR1m7X2Fctov9WP4du3qT7zVw8NSnjT9i2gF67pjs8pL` | `fb28caff6c39efbad62e97826314e5653a204661767a722a4f27c7e99e42c014` |
| `transact_4x4` | `QmSQzARopjufLCiJJm7UwoQesBykfAPp3hgggoNexvT9Xj` | `9d300515c9d1eb894ba14de0d336602c5abfcf8dc3aba058fb80e94be63e8278` | `QmXwKSLhhWSXb6VrSth5UmUeU6oqQzVJ7gyz1BQemCT5X6` | `3a8cdb10ede535c64303b198e2db9a4c8c9c5a49bb340c487a220dd64ee47c95` | `QmYcQ1XH72Fyw3cMKnmPwGFG2XjpGa6VCHrvYZ1WqEEsaV` | `aafac3ff67eedcc985193ad7521a0ab3b7f414a4d44784d6e18ae5043a6baf8a` |
| `transact_4x5` | `QmdvSCBYp8KmQn1fXoXVCoSNnRK48YW3tPugwbu4cmqtst` | `6b0fa46c5281c542cdd03967a61e35be33b5b26368d1e0c0758c8e760a4f336d` | `QmZD8eJfD7b8V6GcJWmefN5yth2GVRnApqZaAHBmNPkS84` | `239041de4d4d28356afd61cffbd2b2e8909c7e843b923aed8d79c7364bda5345` | `QmebjYE62JuhYEfN4WEEcam7ekAgSDxZtcLbSs7DFhSZFP` | `39fe66bc2f4b593edab1d48adca7631fcda12649616c4d3eea416791f679a4a9` |
| `transact_5x1` | `QmSLhAjbPvZnmsKw6rdFKLkxSRRybQ7qC9ad4tJc71sCZD` | `97bcc3a093377fb05284c1fa4f4bf767cd31ff65b37a9939e3bf11490c2f3ea5` | `QmPoKAtWh7y3krE8J2xW1yNyzM37qnbiJdTa6Bxuc4PgJg` | `895add3547d0d33eaae16287148a1596fc9ca6d61a7a5cdfc3461c1633e8736f` | `QmZxQxY5aFD1uDyNqM363r12TCcW11JL3QFrPZk1DwsEkS` | `b798641ce2b9c702ce11449f051d8f936e328812695504fda4929f164a765d1d` |
| `transact_5x2` | `QmafBCp4q6JBi32nf3mh9vRQweawDUinsnbE22LucwNdpX` | `0f17ff4ef508e5270445d8e31ba02a62e2f3a2641315de1fa3fc867d0204d3f3` | `QmXUNAF9ygw73jzXWt8EXnx1PgbYNK72axGw74eqb4Qbe5` | `e2f5f69e7365e63329fc840974b4a6b0c13553b9829dc4c95f45fd71fbc86baa` | `QmZ69Z1NPyic5CFMHNqLrRhWrk2MYwpdUY1pH9iQqHDnzc` | `3c5e01915d911b871f6f0842282f104a0fded5c3bf62f7f847ba1dfda8e510e9` |
| `transact_5x3` | `Qmef2WUpyDhR5D7zKfuL1E5B74j6aULwy8LMjPoTqG7T8s` | `d81f31dbdf4fc280b0ef623aa59f7f9de654d5c823ddbf42a2887a48e867edfe` | `QmbN5PFBpVYxDpep1Ufx3daj4spMobrK2tgMMj7LA4faRg` | `c9b2d185fea95ad798a6f8be531d7d4454aa5c4a6285a8c5ec1d9d4709487020` | `QmfHaArVz3xVhsfP95cAkqbNJWTSUaGGf7c5NAPitWzGt5` | `18737c2c6862859010489e7f4801ed66d6987dd07e70131036136226d26d1f7e` |
| `transact_5x4` | `QmVCaAbfa2X3kKwSdspdWsbxaymk9KGnR3CqD7M3sP5ysm` | `919b0f67f716b3ea8ad0ea193d99a780a9d0fea1f4061eab9a2a19002970ea73` | `QmYxpCDaTUezGY5biv3uzzm9ZY2muTtY67FfepX1hA7KwL` | `3f974b64a084bfa5bcf2b1f700e643ea6b7bc37e35f30e588ef6b80e21d0ef5b` | `QmaM7Unbaa3uV1E4nu8HB7fQG4We82CMUduj99NEXQzZ6i` | `d042860c5b0f6125370cdc308ea8216ce8b29879b0f6951248704c1b4b9ee795` |
| `transact_5x5` | `QmT75hGWy2nHwzKytai279ZjAATiry6azbh2zra8dH7rva` | `b6c7632afb0624f09f1bd1c0a75e345a105a00e48ad4b545c03085292e37a188` | `QmeEnULbicqrkjPXX4ZjmNNGUKK7XyCRz2kfviGxXrRpvH` | `7c70692fc7e41e7dec43159d18ca8aef73891f945e09019e4ebe5d7ea0673ed5` | `QmdKsKq2BjxebvqxhdCQpCRuUhArRU48rmyQYWBs7bGR1N` | `8483810134671559f8ca3f35bb0da19e51feb6bc4efa573b44099789c07e33d9` |

---

## 2. Live-Verified Per-Chain Deployment Records (2026-12-06)

All four core protocol contracts (`PoolVault`, `Entrypoint`, `Keystore`, `ASPRegistry`) are EIP-1967 upgradeable proxies. Cloak verifies live proxy implementation slots, verifier bytecode hashes, and `/v1/details` processor pins before proving.

### 2.1 Sepolia Testnet (`chainId: 11155111`) — Phase 1 Gate

- **ASP:** `https://api-dev.0xbow.io` · X25519 pubkey `0x18656ba6d7862cb11d995afe20bf8761edee05ec28aa29bfbcf31ebd19dede71` · `fromBlock: 10994884` (`poolId: "4"` in `/global/public/entrypoints`)
- **Relayer:** `https://relayer-v2-staging-149184580131.us-east1.run.app` (`/v1/details` v1.0.0) · Relayer signer EOA `0x4Ba5fF376865b370790A56276C63e7984DCFf1f7`
- **Live Drift Caught in Phase 0:** Docs still cite older V9 `PrivacyPoolRelay` (`0x762665Dc…497f6e`, 3,121 bytes), whereas live staging `/v1/details` returns the upgraded `PrivacyPoolRelay` **`0x7430cc030d7eb8C83E76cD983996982C8C054204`** (6,697 bytes). Always cross-check `/v1/details` against on-chain bytecode at runtime!
- **Verifier Compatibility Warning:** Sepolia `depositVerifier` (`0x6b780f56…`, codehash `0xe658d2e9…`) differs in 670 bytes (Groth16 VK curve points) from Base/Ethereum (`0x4553d31b…`). Phase 1 Sepolia live dry-run MUST verify `deposit` proof acceptance against `0x6b780f56…` before enabling transfers.

| Contract | Proxy / Address | EIP-1967 Implementation / Codehash |
| --- | --- | --- |
| `PoolVault` | `0x09b94d3127019298757A6ceeB7911922085f7C01` | Impl `0x94515c7469eb8be37a5188f6ebe327bf8a9753a8` |
| `Entrypoint` | `0xEB3e3961008952348445513e418ad6F43C23ca9a` | Impl `0x6370b20d1afdde4a6681f43a3124e863279c4454` |
| `Keystore` | `0x6d264aCb9C3A7A3105c29470AfE2F5F1EC203C73` | Impl `0x2aa77fa12ec391df772157e223f6b1d9862c20ad` |
| `ASPRegistry` | `0x35D29EFDCf067599ab4A53cf40229477f0b1cA9c` | Impl `0x3e98ed1a80d16a92d42314809b5e11a612fb98d2` |
| `PrivacyPoolRelay` | `0x7430cc030d7eb8C83E76cD983996982C8C054204` | Non-proxy (6,697 bytes; live `/v1/details`) |
| `depositVerifier` | `0x6b780f56aa1007AbD19980Cef5b8a68a74F34d06` | `codehash 0xe658d2e96dcf785acf351f888dab179628e9afb6c33a949de580753e30e8ed77` |
| `ragequitVerifier` | `0x03b81C5620A5A736cC7084337BD0eBE272ff6f0a` | `codehash 0xabf1d6b0b71704ded1ae8e2fd9784c744e7a0f561a70a76a99e075b84afd4a4a` |

**Sepolia Live `Entrypoint.assets(...)` Routes (no yield routers; `swapsSupported: false`):**

| External Asset | Pool Asset | Decimals | Enabled | Min Amount | Vetting Fee | Fixed Relay Fee |
| --- | --- | --- | --- | --- | --- | --- |
| `ETH` | `0xEeee…EEeE` (direct) | 18 | `true` | `1 wei` | `0 bps` | `21000` + `10 bps` |
| `USDC` | `0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238` (direct) | 6 | `true` | `1 unit` | **`100 bps` (1.00%)** | `21000` |
| `USDT` | `0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0` (direct) | 6 | `true` | `1 unit` | `0 bps` | `21000` |

### 2.2 Base Mainnet (`chainId: 8453`) — Phase 2 Independent Gate (Priority for Venice / Surplus x402 AI Funding)

- **ASP:** `https://api-v2.0xbow.io` · X25519 pubkey `0x3f651e2321b9b78c3690064b025b610942cbf755e28d44726378cf853cfd8f34` · `fromBlock: 52818508` (`poolId: "5"`)
- **Relayer:** `https://relayer-v2-prod-149184580131.us-east1.run.app` (`/v1/details` v1.2.0) · Relayer signer EOA `0x9e2f1B234953F46c6091636290E9035618EA3C07`
- **Critical Phase 0 Finding (Base Asset Route):** Plain Base `USDC` (`0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913`) is **`enabled: false`** in `Entrypoint.assets`. On Base, USDC enters/exits the shielded pool **exclusively as 18-decimal `ppUSDC` Aave yield shares** (`0x4a5B11c3898367664D94B43bE1DcEA163BB1D094`) wrapped/unwrapped via `PPRouter` (`0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e`) and `PPYieldTokenZap` (`0x34F9F5c4788a60eae7A8901d83E0bbe56Ab43251`). For Phase 2 Venice/Surplus Base AI funding, unshielding MUST unwrap `ppUSDC → USDC` via `PPRouter.withdrawToUnderlying` into a dedicated isolated Cloak Base wallet before executing signed Venice `POST /api/v1/x402/top-up` or Surplus x402.

| Contract | Proxy / Address | EIP-1967 Implementation / Codehash |
| --- | --- | --- |
| `PoolVault` | `0x0Eb42804BF897662aF851370eaeAdcDBEC1b97ed` | Impl `0x5f89cd5c3610c2ad870b1b33126d209fecdb69c7` |
| `Entrypoint` | `0xca1e072236D231130059eeA6Bfceb7F4e9a1F0C3` | Impl `0xce641ed02c54b074be5d04ce345d1cedeaaf39ed` |
| `Keystore` | `0x6E463391c79b7e1A88eF26E0B023f9A6C9938a71` | Impl `0x7b915008ffa267271e9e328430fe328ea02c5f04` |
| `ASPRegistry` | `0x259C0BEa1d783c202509BD3b2688d23b8AEf58B0` | Impl `0x046991310b099e86af239d3a4f3ab3e196f24ec7` |
| `PrivacyPoolRelay` | `0x01a8Fa4dbb60187aD8d3c3d08E7Fb8C14198A461` | Non-proxy (6,697 bytes) |
| `RelaySwaps` | `0xd0395c08DD8eA7671a7A65bDca8E473e8E8260a8` | Non-proxy (17,152 bytes; `swapsSupported: true`) |
| `depositVerifier` | `0x2b77560931C0E502e07a1Ed6deEa6595C49b78d4` | `codehash 0x4553d31b9e821dd56a5f09a658d79197d88965822e20ec22cb7f29df62af382f` |
| `ragequitVerifier` | `0x14C1D6213a3EEa5898802Bb0427951e83Ca91BF9` | `codehash 0x62104936399e7ede06eeb56294c555105eb4e8c81ef60f94570005821052d89b` |

**Base Live Asset & Yield Routes (`vettingFeeBPS: 0` across all enabled assets):**

| External Asset | Shielded Pool Asset | Router (`PPRouter`) | Zap (`PPYieldTokenZap`) | Min / Max Relay Fee |
| --- | --- | --- | --- | --- |
| `ETH` (18 dec) | `0xEeee…EEeE` (direct) | `PrivacyPoolRelay` | — | `0.004 ETH` / `0.5 ETH` |
| `USDC` (`0x8335…2913`, 6 dec, direct `enabled: false`) | **`ppUSDC`** (`0x4a5B…D094`, 18 dec, `enabled: true`) | `0xaaE55aFcF94c1604C5713CD19510c5140e8Afa0e` | `0x34F9F5c4788a60eae7A8901d83E0bbe56Ab43251` | `10` / `1200` shares |
| `ETH` / `WETH` (`0x4200…0006`, 18 dec, direct `enabled: false`) | **`ppETH`** (`0x319a…dd49`, 18 dec, `enabled: true`) | `0xc0FBB5D5936a6f089C1B30Ff0Fd0BEAd27b9F766` | `0x6C17bE9c864254CA4b2d36223f31AdE94B4d64c2` | `0.004` / `0.5` shares |

### 2.3 Ethereum Mainnet (`chainId: 1`) — Phase 2 Independent Gate

- **ASP:** `https://api-v2.0xbow.io` · X25519 pubkey `0x3f651e2321b9b78c3690064b025b610942cbf755e28d44726378cf853cfd8f34` · `fromBlock: 25893288` (`poolId: "1"`)
- **Relayer:** `https://relayer-v2-prod-149184580131.us-east1.run.app` · Relayer signer EOA `0x9e2f1B234953F46c6091636290E9035618EA3C07`
- **Core Proxies & Implementations:** Byte-for-byte identical proxy & EIP-1967 implementation addresses and verifier bytecode hashes (`0x4553d31b…`, `0x62104936…`) as Base (`depositVerifier = 0xEe96Ca04d2Ab2eC9A8803eb78F39b2875dFF6fdf`, `ragequitVerifier = 0x5a06582115953E2cAbeD8e6A0EeAE35BA430118f`).
- **Assets:** `ETH` direct (`0.004`–`0.5 ETH`); plain `USDC`/`USDT`/`WETH` are `enabled: false` and enter strictly as 18-decimal Aave yield shares:
  - `ppUSDC` (`0xC246…1ad6`) · router `0xe76E793d776c1e207aD7a7fa7C57d27420d85110` · zap `0x9Ea986BcDF6784D85B518b15bEEE1E65b585817B` (`10`–`1200` shares)
  - `ppUSDT` (`0xA4cF…0426`) · router `0x13a0b86bac3e0C29bd64fED7BCD2EE84f371f41C` · zap `0xDC3D922df81FC7B7f58229431ED91acB0482f3A5` (`10`–`1200` shares)
  - `ppETH` (`0x6605…83B7`, `nativeMode: true`) · router `0x77613D670BB9fD48A9898D0eac8ebf21B566F960` · zap `0x33c1eEf370bBb447414156CFc4fDABD434776EAf` (`0.004`–`0.5` shares)

### 2.4 Runtime Validation Rules (Never Statically Pin Rotating Roots)

1. **ASP Root Validation:** Never statically pin ASP roots. Before proving, fetch bulk leaves (`GET /association-set/leaves?chainId=<id>&entrypoint=<ep>`) and verify `BigInt(aspRoot) == ASPRegistry.latestASPRoot()` on-chain via RPC quorum.
2. **Bulk-Only ASP Privacy Rule:** Individual note lookups (`GET /labels/<decimalLabelHash>/status`) are **hard-blocked** inside Cloak's Rust broker (`pp asp bulk-only`), preventing the ASP from linking a specific deposit label to the caller's session.
3. **Relayer `/v1/details` Processor Cross-Check:** Fetch `/v1/details` at runtime, verify `contracts.poolVault` & `contracts.entrypoint` match the pinned chain manifest, and bind `transactParams.processor` strictly to the proof-bound `PrivacyPoolRelay` or `PPRouter` address listed in `/v1/details`.

---

## 3. Host-Owned Replaceable Interface (`PrivacyPoolsBackend`)

All `@0xbow/privacy-pools-v2-sdk` types are confined strictly inside `wallet/privacy-pools-worker/src/adapter.mjs`. The Rust coordinator (`wallet/engine/src/privacy_pools.rs`) owns the narrow 6-operation `PrivacyPoolsBackend` trait:

1. **`capabilities_and_sync`:** Verifies chain manifest, live `Entrypoint.assets`, on-chain `ASPRegistry.latestASPRoot()`, and bulk/range note sync (`pp_rpc` + `pp_asp` bulk endpoints only).
2. **`prepare`:** Pre-warms SHA-256-verified circuit artifacts and syncs Merkle/ASP state **before** requesting any short-lived relayer quote; returns an exact `planSha256` with asset/share/fee/privacy disclosures.
3. **`authorize`:** Enforces host-level owner confirmation (Touch ID / Windows Hello / USB hardware policy) bound to `planSha256` before any spend proof executes.
4. **`prove_and_submit`:** Generates Groth16 proofs locally inside the zero-network sandboxed worker and submits strictly through the Rust transport broker.
5. **`reconcile`:** Persists opaque `CSW2` `RecoveryRow` / `opId` records before submission and checks on-chain `PoolVault.spentNullifiers(nf)` before any retry, cancel, or failover.
6. **`export_and_restore`:** Serializes/restores note and recovery state strictly inside Cloak's `0o600` `CSW2` vault.

---

## 4. Explicit Custody & Secret Boundary (Phase 0–1 Decision)

### Chosen Model: **Host-Enforced Per-Operation Authorization with Volatile Session-Scoped Worker Keys**

- **How keys are derived:** The host EVM signer (or USB-only Ledger/Trezor in Phase 1 hardware testing) signs the canonical EIP-712 `Standardized Secret Derivation` v1 payload (`domain = { name: "Standardized Secret Derivation", version: "1", verifyingContract: 0x0, salt: keccak256(toHex("TODO-privacy-pools-v2")) }`, `SecretDerivation(string purpose, bytes32 addressHash)`). The 65-byte ECDSA signature is passed once over stdin IPC to `KeystoreManager.fromSignature(...)`, deriving `privateNullifyingKey`, `privateRevocableKey` (at `revocableKeyIndex`), `viewingPrivateKey`, and `viewingPublicKey`.
- **Honest Security Disclosure (Mandatory in UI & Docs):** Keeping the master BIP-39 seed out of JavaScript does **not** remove spending authority from the unlocked worker once EIP-712-derived `privateNullifyingKey` and `privateRevocableKey` enter worker RAM. A compromised unlocked worker could construct spend proofs while unlocked.
- **Compensating Controls Enforced by Cloak:**
  1. **Volatile RAM Only:** Derived keys and signatures are never written to disk, `localStorage`, or logs (`worker.mjs` scrubs all `0x[0-9a-f]{64,}` hex strings on stderr/errors; verified by `phase0_sdk_manifest_and_deterministic_eip712_recovery_zero_secret_logs`).
  2. **Per-Operation Host Gate:** Every spend/withdraw/ragequit requires explicit host owner authentication (`Touch ID` / `Windows Hello`) bound to `planSha256` before the host dispatches `prove_and_submit` or allows the broker to forward `pp_relayer` submission.
  3. **Deterministic Recovery & Rotation:** Re-signing the exact payload from the same wallet recovers identical keys across cold restarts (`revocableKeyIndex` persisted in encrypted `CSW2` and recoverable via `discoverRevocableKeyIndex`).
  4. **Deterministic Teardown:** Wallet lock, window close, sleep, or `SandboxedPrivacyPoolsWorker::drop` immediately wipes in-memory keys and terminates the Node subprocess (`SIGTERM`/`SIGKILL` + `wait()`).
  5. **Hardware Readiness Boundary:** Real physical Ledger/Trezor USB EIP-712 signing is NOT claimed until tested on physically plugged-in devices in Gate 2.

---

## 5. Transport Boundary Proof (Zero-Network Worker + Rust IPC Broker)

Because Node/`undici` enables TLS session resumption and connection pooling by default, the worker runs with **zero network access and read-only filesystem** under macOS `/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))'` (with `HOME` stripped from env, and failing closed on platforms without an OS sandbox) and routes every request via `BrokerHttpClient` (`IHTTPClient`) and `BrokerRpcInteractor` (`IRPCInteractor`) over bounded stdin/stdout IPC (`<= 32 MiB` frame cap) to `wallet/engine/src/privacy_pools.rs::PrivacyPoolsBroker` → `wallet/engine/src/http.rs::build_client`:

- `rustls::client::Resumption::disabled()` (no TLS session ticket linkage)
- `pool_max_idle_per_host(0)` (no cross-op connection reuse)
- `redirect::Policy::none()` + explicit 3xx rejection (no allowlist/Tor escape via HTTP redirects)
- Mandatory `HTTPS_PROXY` (fail-closed `pp broker proxy_required` when unset, userinfo URLs refused, non-loopback `CLOAK_WALLET_NO_PROXY` refused) with fresh `Proxy-Authorization` (`IsolateSOCKSAuth`) scoped per `(role, op_id)` across four strict roles: `pp_rpc`, `pp_asp`, `pp_relayer`, `pp_artifact`
- Stripped tracking/auth headers (`cookie`, `authorization`, `x-forwarded-for`, `x-real-ip`, `origin`, `user-agent`, `host`, `proxy-authorization`, `referer`), percent-decoded ASP bulk-only path allowlist (blocking `/labels` and `/%6cabels`), strict pinned-only `pp_artifact` downloads (`artifact_unpinned` fail-closed), and bounded response caps (`16 MiB` API / `128 MiB` artifact).

### Verified Phase 0 Broken-Tunnel & Sandbox Trace (`wallet/engine/tests/privacy_pools_phase0.rs`)

| Vector Tested | Mechanism | Observed Result | Clearnet Canary Hits |
| --- | --- | --- | --- |
| Worker direct `fetch(...)` / TCP / DNS | `sandbox-exec (deny network*)` | Blocked (`fetch failed` / `EPERM` / `ENOTFOUND`) | `0` |
| Worker disk write (`fs.writeFileSync`) | `sandbox-exec (deny file-write*)` | Blocked (`EPERM`, file not created) | `0` |
| Missing `HTTPS_PROXY` & userinfo URLs | Rust `PrivacyPoolsBroker` | Blocked (`blocked:pp broker proxy_required` / `userinfo`) | `0` |
| `pp_rpc` / `pp_asp` / `pp_relayer` / `pp_artifact` over broken `HTTPS_PROXY` | Rust `PrivacyPoolsBroker` | Failed closed (`failed:network`), distinct `Proxy-Authorization` | `0` |
| `pp_asp` `/labels/999999/status`, `/%6cabels/123/status`, `/%256cabels/123/status` | Percent-decoded ASP bulk-only firewall | Blocked before proxy (`blocked:pp asp bulk-only`), 0 proxy hits | `0` |
| Retry across distinct `op_id` (`op-rpc-2`) | Rust `PrivacyPoolsBroker` | Failed closed with brand-new distinct `Proxy-Authorization` | `0` |
| HTTP `302` redirect to canary host | Rust broker `redirect::Policy::none()` | Blocked (`blocked:redirect_302`) | `0` |
| Tampered & unpinned circuit `.wasm` artifacts | Rust broker exact-pin + SHA-256 check | Blocked (`artifact_sha256_mismatch` & `artifact_unpinned`) | `0` |

---

## 6. Parallel Candidate Evaluation: Kohaku PR #258 (`@kohaku-eth/privacy-pools`)

Evaluated live against `ethereum/kohaku` PR #258 head commit **`65cf571062ceb25f703046bb068ae7f48290b46d`** (36 patches) and npm `@kohaku-eth/privacy-pools@0.1.0-alpha.33..41`:

| Criterion | Direct `@0xbow/privacy-pools-v2-sdk@1.1.0` Adapter (Selected) | Kohaku PR #258 (`65cf5710`) |
| --- | --- | --- |
| **Release & Package Status** | Published on public npm (`1.1.0`), immutable SRI hash, 27 ceremony circuits pinned | Open unmerged PR (`UNAUDITED`, alpha); published npm package still v1 (`@fatsolutions/privacy-pools-core-circuits`) |
| **Underlying SDK Pin** | Direct `@0xbow/privacy-pools-v2-sdk@1.1.0` (latest yield + stealth + cross-chain APIs) | Wraps `@0xbow/privacy-pools-v2-sdk@1.0.2` (lags `1.1.0`, adds extra Kohaku plugin/Redux/provider layers) |
| **Transport Injection** | Direct `.withHttpClient(IHTTPClient)` + `.withRpcInteractor(IRPCInteractor)` straight to Rust IPC broker | Adapts `IHTTPClient` over Kohaku `host.network.fetch` & `IRPCInteractor` over `@kohaku-eth/provider` (extra hop, no native `IsolateSOCKSAuth` role separation) |
| **Base / Mainnet `ppUSDC` Yield Shares** | First-class `YieldDeployment`, `PPRouter`, `PPYieldTokenZap`, `/v1/details` yield metadata | Not yet wired for `ppUSDC`/`ppETH` `PPRouter` yield-share unwrapping needed for Base AI funding |
| **EIP-712 Derivation** | Canonical `Standardized Secret Derivation` v1 (`APP_IDENTIFIER = "TODO-privacy-pools-v2"`) | Same canonical EIP-712 payload + dedicated BIP-32 path `m/28784'/2'/<idx>'` (good pattern to mirror!) |
| **Integration Burden** | Lowest — 1 thin adapter file (`src/adapter.mjs`) behind Cloak's `PrivacyPoolsBackend` | Higher — pulls `@kohaku-eth/plugins`, `@kohaku-eth/provider`, `@reduxjs/toolkit`, `ox` |

### Phase 1 Recommendation
**Select pinned `@0xbow/privacy-pools-v2-sdk@1.1.0`** behind Cloak's host-owned `PrivacyPoolsBackend` interface for Phase 1 (Sepolia) and Phase 2 (Base & Ethereum canaries), adopting Kohaku PR #258's clean BIP-32 path separation (`m/28784'/2'/<account>'`) for software-wallet EIP-712 signers. Keep `PrivacyPoolsBackend` strictly SDK-agnostic so Cloak can adopt Kohaku v2 or a native Rust prover once all 7 readiness criteria in the integration plan are satisfied.

---

## 7. Phase 1 Sepolia Verification Record (Verified 2026-12-06)

- **Critical per-chain Groth16 ceremony split proven live via `eth_call verifyProof`:**
  - **Sepolia (`11155111`) `depositVerifier` (`0x6b780f56aa1007AbD19980Cef5b8a68a74F34d06`, codehash `0xe658d2e96dcf785acf351f888dab179628e9afb6c33a949de580753e30e8ed77`):**
    - `@0xbow/privacy-pools-v2-sdk@1.1.0` `DEFAULT_CIRCUIT_MANIFEST` (`Production` ceremony) → `verifyProof` returns `false` (`0x...00`).
    - `@0xbow/privacy-pools-v2-sdk@1.0.0` `DEFAULT_CIRCUIT_MANIFEST` (`SepoliaStaging` ceremony, `deposit.zkey` CID `QmapgvDJc2ZSA3FLi9YwA7vd7QNThD2LKa17Zyn4pnDQ6S`, SHA-256 `0e64b6d15ea540b3ab04d5596ab45d1ed6df0872e0261a850039372104837b30`) → `verifyProof` returns **`true` (`0x...01`)** on live Sepolia.
  - **Base (`8453`) `depositVerifier` (`0x2b77560931C0E502e07a1Ed6deEa6595C49b78d4`) & Ethereum (`1`) `depositVerifier` (`0xEe96Ca04d2Ab2eC9A8803eb78F39b2875dFF6fdf`) (codehash `0x4553d31b...`):**
    - `@0xbow/privacy-pools-v2-sdk@1.1.0` `DEFAULT_CIRCUIT_MANIFEST` (`Production` ceremony) → `verifyProof` returns **`true` (`0x...01`)** on live Base and live Ethereum.
- **Runtime verifier pinning:** `SandboxedPrivacyPoolsBackend::capabilities_and_sync` verifies live `keccak256(eth_getCode(depositVerifier))` against the frozen chain manifest (`pp verifier codehash_mismatch` fail-closed) and selects `CeremonyTier::for_chain_id(chain_id)` before proving.
- **Read-only local artifact cache (`VerifiedArtifactCache`):** Downloads missing ceremony files strictly through `PrivacyPoolsBroker` (`pp_artifact`, exact final-segment SHA-256 pin), stores them atomically with `0o400` permissions inside a `0o700` host directory, re-verifies SHA-256 on every load (`pp artifact cache_tampered` fail-closed), and passes only verified local file paths to the `(deny file-write*)` worker (`VerifiedLocalPathArtifacts`, which re-verifies SHA-256 in worker RAM before `Groth16Prover`) — zero base64-encoded `.zkey` blobs traverse JSON IPC.
- **Formal proof (`formal/models/PrivacyPoolsV2Lifecycle.tla`):** Verifies all 5 Phase 1 safety invariants (`NoProvingWithMismatchedVerifier`, `NoSpendOfPendingAspNote`, `NoSubmitWithExpiredQuoteOrStaleAspRoot`, `NoSilentSelfRelayOrRagequitFallback`, `NoDoubleSpendAfterTimeoutOrCrash`) and `InFlightOpEventuallyReconciles` liveness across 6 model configs (1 safe + 5 unsafe mutations) and 3 conformance traces in `formal/check.py`.
- **Honest Gate 1 live-tx boundary:** Phase 1 proves real Groth16 `deposit` proving from Cloak's `0o400` read-only cache, live Sepolia `depositVerifier.verifyProof == true`, live 33k-leaf Poseidon LeanIMT vs `ASPRegistry.latestASPRoot()`, live staging relayer `/v1/details`, CSPRNG note salts + high-entropy 32-byte host-keyed `CSW2` vault encryption + post-fee change accounting, and the complete deterministic lifecycle & 9-vector failure-mode suite. Real ABI-encoded `Entrypoint.deposit` / `ProofService.proveTransact` + signed EIP-1559 Sepolia on-chain broadcast with a funded testnet EOA is the explicit next Gate 1 step before moving to Base/Ethereum mainnet canaries.

---

## 8. Base Mainnet Anvil Fork End-to-End Verification & Hardening Record (2026-12-09)

All Privacy Pools v2 cluster defects (`M3`, `M4`, `M5`, `M12`, `M13`, `M14`, `M15`, `M16`, `M45`, `M46`, `M76`, `M77`, `M78`, `A39`, `P4`) plus live-protocol contract mismatches discovered during fork testing are verified end-to-end against real deployed Base Mainnet (`8453`) contracts in `wallet/engine/tests/privacy_pools_v2_e2e_fork.rs`:

- **Runtime Mainnet Signing Gate (`M16`):** `PrivacyPoolsLiveSession` no longer hardcodes `allow_mainnet_signing: true`. Mainnet (`1`, `8453`) signing requires runtime verification (`verifier_codehash_verified && relayer_processor_verified && !last_verified_asp_root.is_empty()`), keeping `build_and_sign_eip1559_tx` fail-closed (`pp tx mainnet_locked`) whenever runtime contract/ceremony verification has not succeeded.
- **Keystore Auto-Registration & Spender-Pinned ERC-20 `approve` (`M5`):** Fresh accounts automatically execute `Keystore.setAuthPolicy` and `Keystore.setViewingKey` before deposit/ragequit (`privacy_pools_tx.rs` allowlists manifest `keystore` selectors and spender-pinned ERC-20 `approve` strictly to `Entrypoint`/`PPRouter`).
- **Live Tree Sync, Exact Timestamps, and `Poseidon(label)` ASP Matching (`M76`, `M14`, `M15`):** `syncMerkleTrees` fetches `/{chainId}/public/event-snapshot/payload?entrypoint=...` + typed paginated tail logs (`LeavesInserted`, `LeafInserted`, `LeafUpdated`) and verifies `isKnownRoot()` on-chain on both `PoolVault` and `Keystore`; notes record authoritative on-chain `PoolVault.commitments(commitment)` timestamps in seconds (`>= 1e9`); ASP approval hashes labels via `NoteComputationService.computeLabelHash(label)`.
- **Relayed Withdrawals, Private Transfers, Ragequit, and Yield Shares (`M4`, `M13`):** Verified on forked Base mainnet:
  - Direct `0.02 ETH` deposit -> `ASPRegistry.updateASPRoot` -> relayed withdrawal (`0.008 ETH`) via `/v1/relay/evm/8453/withdrawal` & `PrivacyPoolRelay.relay` (`transact_1x1`).
  - Private transfer (`transact_1x2`): fails closed on unregistered recipients (`pp recipient viewing_key_unregistered`), succeeds on registered recipients, and verifies only the recipient's viewing key decrypts the emitted `Note(bytes32,bytes)` event.
  - Public exit (`Ragequit`) on real `PoolVault.ragequit`, with `PoolVault.spentNullifiers(uint256)` decoded as `uint256` spend timestamp (`when_ > 0`) and TOCTOU-guarded dropped-tx reconciliation (`M3`, `M12`, `M46`).
  - Base yield-share round-trip (`100 USDC -> ppUSDC -> 50 ppUSDC -> >= 50.00 USDC`) via `PPRouter.depositExactShares` & `PPRouter.withdrawToUnderlying`, failing closed below the 10-share minimum (`pp prepare min_amount`).
- **Fail-Closed RPC, Relayer Fees, Cache Self-Heal, and Release Worker Pinning (`M45`, `M77`, `M78`, `A39`, `P4`):** Finality and `eth_maxPriorityFeePerGas` RPC errors fail closed; relayer `feeAmount` requires strict decimal validation; corrupted cached circuits and read-only `.tmp` files self-heal from pinned gateways; `phase2_views` never substitutes user notes for pool crowd metrics; release builds ignore env/relative worker path overrides.
