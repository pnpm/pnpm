-- Published versions of a Maven artifact, ordered by `position` as
-- maven-metadata.xml lists them. `snapshot` holds JSON snapshot metadata for
-- `-SNAPSHOT` versions.
CREATE TABLE IF NOT EXISTS maven_versions (
    namespace TEXT COLLATE "C" NOT NULL,
    name TEXT COLLATE "C" NOT NULL,
    version TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    last_updated TEXT COLLATE "C" NOT NULL,
    snapshot TEXT COLLATE "C",
    PRIMARY KEY (namespace, name, version)
);
CREATE INDEX IF NOT EXISTS maven_versions_by_position
    ON maven_versions (namespace, name, position);

-- Published files of a Maven artifact version, ordered by `position`.
-- `entry` holds filename, digests, size, and upload_time.
CREATE TABLE IF NOT EXISTS maven_files (
    namespace TEXT COLLATE "C" NOT NULL,
    name TEXT COLLATE "C" NOT NULL,
    version TEXT COLLATE "C" NOT NULL,
    filename TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    entry TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (namespace, name, version, filename)
);
CREATE INDEX IF NOT EXISTS maven_files_by_position
    ON maven_files (namespace, name, position);

-- Release filenames permanently reserved after deletion from a Maven artifact,
-- so a deleted release file can never be uploaded again.
CREATE TABLE IF NOT EXISTS maven_removed_files (
    namespace TEXT COLLATE "C" NOT NULL,
    name TEXT COLLATE "C" NOT NULL,
    version TEXT COLLATE "C" NOT NULL,
    filename TEXT COLLATE "C" NOT NULL,
    generation BIGINT NOT NULL,
    PRIMARY KEY (namespace, name, version, filename)
);
