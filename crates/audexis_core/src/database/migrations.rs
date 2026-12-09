use std::collections::HashSet;

use sqlx::migrate::{Migrate, MigrateError, Migrator};

pub async fn apply_pending(
    conn: &mut impl Migrate,
    migrations: &Migrator,
) -> Result<(), MigrateError> {
    conn.ensure_migrations_table().await?;
    if let Some(version) = conn.dirty_version().await? {
        return Err(MigrateError::Dirty(version));
    }

    let mut applied = HashSet::new();
    for record in conn.list_applied_migrations().await? {
        if !migrations.iter().any(|m| m.version == record.version) {
            return Err(MigrateError::VersionMissing(record.version));
        }
        applied.insert(record.version);
    }

    for migration in migrations.iter() {
        if !migration.migration_type.is_down_migration() && applied.insert(migration.version) {
            conn.apply(migration).await?;
        }
    }
    Ok(())
}

pub(super) async fn run(pool: &sqlx::SqlitePool) -> Result<(), MigrateError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    apply_pending(&mut *tx, &sqlx::migrate!("src/database/migrations")).await?;
    tx.commit().await?;
    Ok(())
}
