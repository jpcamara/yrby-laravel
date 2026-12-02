use laravel::db::seeder;
use laravel::model::create;

use crate::models::{Post, User};

/// Two teams. Ada and Grace are on team 1, which has two posts; Mallory is on
/// team 2, which has one. Everyone's password is "password". Safe to run twice.
#[seeder(default, without_events)]
pub async fn database() -> laravel::Result<()> {
    for (name, email, team_id) in [
        ("Ada", "ada@example.com", 1),
        ("Grace", "grace@example.com", 1),
        ("Mallory", "mallory@example.com", 2),
    ] {
        User::first_or_create(
            User::email.eq(email),
            create!(User {
                name,
                password: "password",
                team_id,
                ..
            }),
        )
        .await?;
    }
    for (title, team_id) in [
        ("Team notes", 1),
        ("Mallory's plans", 2),
        ("Scratch pad", 1),
    ] {
        Post::first_or_create(Post::title.eq(title), create!(Post { team_id, .. })).await?;
    }
    Ok(())
}
