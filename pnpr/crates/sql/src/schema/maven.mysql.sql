-- Published versions of a Maven artifact, ordered by `position` as
-- maven-metadata.xml lists them. `snapshot` holds JSON snapshot metadata for
-- `-SNAPSHOT` versions.
CREATE TABLE IF NOT EXISTS maven_versions (
    namespace VARBINARY(512) NOT NULL,
    name VARBINARY(512) NOT NULL,
    version VARBINARY(256) NOT NULL,
    position BIGINT NOT NULL,
    last_updated VARBINARY(32) NOT NULL,
    snapshot LONGTEXT,
    PRIMARY KEY (namespace, name, version),
    INDEX maven_versions_by_position (namespace, name, position)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_as_cs;

-- Published files of a Maven artifact version, ordered by `position`.
-- `entry` holds filename, digests, size, and upload_time.
CREATE TABLE IF NOT EXISTS maven_files (
    namespace VARBINARY(512) NOT NULL,
    name VARBINARY(512) NOT NULL,
    version VARBINARY(256) NOT NULL,
    filename VARBINARY(512) NOT NULL,
    position BIGINT NOT NULL,
    entry LONGTEXT NOT NULL,
    PRIMARY KEY (namespace, name, version, filename),
    INDEX maven_files_by_position (namespace, name, position)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_as_cs;

-- Release filenames permanently reserved after deletion from a Maven artifact,
-- so a deleted release file can never be uploaded again.
CREATE TABLE IF NOT EXISTS maven_removed_files (
    namespace VARBINARY(512) NOT NULL,
    name VARBINARY(512) NOT NULL,
    version VARBINARY(256) NOT NULL,
    filename VARBINARY(512) NOT NULL,
    generation BIGINT NOT NULL,
    PRIMARY KEY (namespace, name, version, filename)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_as_cs;
