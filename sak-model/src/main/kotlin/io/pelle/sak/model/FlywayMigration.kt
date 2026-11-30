package io.pelle.sak.model

import org.flywaydb.core.Flyway
import javax.sql.DataSource

// the only code that touches flyway: migrates the database with the sql migrations in db/migration;
// target null migrates to the last one. A database with tables but without the history of flyway is
// refused
internal fun migrateSchema(
    dataSource: DataSource,
    target: String? = null,
) {
    Flyway
        .configure()
        .dataSource(dataSource)
        .locations("classpath:$MIGRATIONS")
        .failOnMissingLocations(true)
        .apply { target?.let { target(it) } }
        .load()
        .migrate()
}

private const val MIGRATIONS = "db/migration"
