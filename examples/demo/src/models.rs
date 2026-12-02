use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::time::Timestamp;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub team_id: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Post {
    pub id: i64,
    pub team_id: i64,
    pub title: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Post {
    /// The key of the yrby document that holds this post's body.
    pub fn body_key(&self) -> String {
        format!("posts/{}/body", self.id)
    }
}

pub struct PostPolicy;

#[policy]
impl PostPolicy {
    /// Everyone on a post's team may edit it.
    pub fn edit(user: &User, post: &Post) -> bool {
        user.team_id == post.team_id
    }
}
