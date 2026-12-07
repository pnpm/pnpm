-- Published versions of a Maven artifact, ordered by `position` as
-- maven-metadata.xml lists them. `snapshot` holds JSON snapshot metadata for
-- `-SNAPSHOT` versions.
CREATE TABLE IF NOT EXISTS maven_versions (
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    position INTEGER NOT NULL,
    last_updated TEXT NOT NULL,
    snapshot TEXT,
    PRIMARY KEY (namespace, name, version)
) STRICT;
CREATE INDEX IF NOT EXISTS maven_versions_by_position
    ON maven_versions (namespace, name, position);

-- Published files of a Maven artifact version, ordered by `position`.
-- `entry` holds filename, digests, size, and upload_time.
CREATE TABLE IF NOT EXISTS maven_files (
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    filename TEXT NOT NULL,
    position INTEGER NOT NULL,
    entry TEXT NOT NULL,
    PRIMARY KEY (namespace, name, version, filename)
) STRICT;
CREATE INDEX IF NOT EXISTS maven_files_by_position
    ON maven_files (namespace, name, position);

-- Release filenames permanently reserved after deletion from a Maven artifact,
-- so a deleted release file can never be uploaded again.
CREATE TABLE IF NOT EXISTS maven_removed_files (
    namespace TEXT NOT NULL,
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    filename TEXT NOT NULL,
    generation INTEGER NOT NULL,
    PRIMARY KEY (namespace, name, version, filename)
) STRICT, WITHOUT ROWID;
