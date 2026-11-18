//! Fixed-window rate limits kept in the database, so every replica counts
//! against the same limit.

use rand::Rng;
use sqlx::PgPool;

/// Counts one more action for the subject in the current window and says
/// whether it is still within the limit.
pub async fn allow(pool: &PgPool, subject: &str, limit: i32, window_seconds: i64) -> sqlx::Result<bool> {
    let count: i32 = sqlx::query_scalar(
        "INSERT INTO rate_limits (subject, window_start, count)
         VALUES ($1, to_timestamp(floor(extract(epoch FROM now()) / $2) * $2), 1)
         ON CONFLICT (subject, window_start) DO UPDATE SET count = rate_limits.count + 1
         RETURNING count",
    )
    .bind(subject)
    .bind(window_seconds as f64)
    .fetch_one(pool)
    .await?;

    // Old windows are cleared now and then by whichever request comes along, so no replica needs a timer
    if rand::rng().random_ratio(1, 100) {
        sqlx::query("DELETE FROM rate_limits WHERE window_start < now() - interval '1 day'").execute(pool).await?;
    }
    Ok(count <= limit)
}
