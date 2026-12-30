//! What AI News knows: the stories, their analysis, the posts and the questions. The web's four
//! stores (`store/news*.ts`). It lives as long as the session and not as the page, because an
//! analysis that was asked for goes on being written wherever this person goes, and because the
//! stories are good for half an hour.

use std::time::Duration;

use gpui::{App, Context, Task};
use slack_core::api::ApiError;
use slack_core::apps::assistant::Speaker;
use slack_core::apps::news::{
    self, Account, CACHE_MS, INSIGHTS_FRESH_MS, Insights, Latest, MAX_QUESTION, News,
    SOCIAL_FRESH_MS, Said, Social, WAIT_MS, Wait,
};
use slack_core::dates::now_ms;
use slack_core::model::Role;

use crate::apps::Host;

/// How often an analysis is asked for while it is being written: nothing says so by itself.
const POLL: Duration = Duration::from_secs(5);
/// And its audio, which comes some seconds later, this many times.
const AUDIO_POLL: Duration = Duration::from_secs(10);
const AUDIO_POLLS: usize = 12;

pub struct Today {
    host: Host,
    pub news: Option<News>,
    pub news_loading: bool,
    /// Why there are none, or none newer.
    pub news_error: Option<String>,
    news_at: i64,
    pub insights: Option<Insights>,
    pub insights_loading: bool,
    pub insights_error: Option<String>,
    insights_at: i64,
    /// When the analysis that is being written was asked for.
    pub writing: Option<i64>,
    /// Why the last one that was asked for never came.
    pub write_error: Option<String>,
    /// The analysis is being read aloud: it will be here in a moment.
    pub audio_pending: bool,
    pub social: Option<Social>,
    social_loading: bool,
    social_failed: bool,
    social_at: i64,
    pub said: Vec<Said>,
    pub asking: bool,
    /// Why the last question has no answer.
    pub ask_error: Option<String>,
    _writing: Option<Task<()>>,
    _audio: Option<Task<()>>,
}

impl Today {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            news: None,
            news_loading: false,
            news_error: None,
            news_at: 0,
            insights: None,
            insights_loading: false,
            insights_error: None,
            insights_at: 0,
            writing: None,
            write_error: None,
            audio_pending: false,
            social: None,
            social_loading: false,
            social_failed: false,
            social_at: 0,
            said: Vec::new(),
            asking: false,
            ask_error: None,
            _writing: None,
            _audio: None,
        }
    }

    /// There is something to read, and so to ask about.
    pub fn has_any(&self) -> bool {
        self.insights.is_some() || self.news.as_ref().is_some_and(|it| !it.articles.is_empty())
    }

    /// How many stories the analysis was made from; without one, how many there are.
    pub fn story_count(&self) -> usize {
        let read = self.insights.as_ref().map(|it| it.story_count);
        read.unwrap_or_else(|| self.news.as_ref().map_or(0, |it| it.articles.len()))
    }

    /// The accounts that are followed, and whether what they are couldn't be known: then the
    /// usual one, which says so.
    pub fn accounts(&self) -> (Vec<Account>, bool) {
        match &self.social {
            Some(social) => (social.accounts.clone(), false),
            None if self.social_failed => {
                let usual = Account {
                    key: "instagram#evolving.ai".into(),
                    username: "evolving.ai".into(),
                    display_name: "Evolving AI".into(),
                    ..Account::default()
                };
                (vec![usual], true)
            }
            None => (Vec::new(), false),
        }
    }

    // --- Reading -------------------------------------------------------------------------

    /// What isn't here yet, or has been for a while.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.load_news(false, cx);
        self.load_insights(false, cx);
        self.load_social(false, cx);
    }

    /// Everything again, and another analysis.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_news(true, cx);
        self.load_social(true, cx);
        self.write(cx);
    }

    fn is_guest(&self, cx: &App) -> bool {
        self.host.chat.read(cx).store.me().role == Role::Guest
    }

    pub fn load_news(&mut self, again: bool, cx: &mut Context<Self>) {
        let fresh = self.news.is_some() && now_ms() - self.news_at < CACHE_MS;
        if self.news_loading || (fresh && !again) {
            return;
        }
        self.news_loading = true;
        self.news_error = None;
        cx.notify();
        // Those of someone else on this computer aren't a guest's.
        if again || self.news.is_some() || self.is_guest(cx) {
            return self.read_news(again, cx);
        }
        let work = async move { Ok(news::kept(now_ms())) };
        self.host.ask(work, cx, |this, kept, cx| {
            if let Ok(Some(kept)) = kept {
                let enough = kept.is_fresh(now_ms());
                this.news_at = kept.fetched_at;
                this.news = Some(kept);
                this.news_loading = !enough;
                cx.notify();
                if enough {
                    return;
                }
            }
            this.read_news(false, cx);
        });
    }

    fn read_news(&mut self, again: bool, cx: &mut Context<Self>) {
        let api = self.host.api.clone();
        let work = async move { api.news(again).await.inspect(news::keep) };
        self.host.ask(work, cx, |this, answer, cx| {
            this.news_loading = false;
            match answer {
                Ok(news) => {
                    this.news = Some(news);
                    this.news_at = now_ms();
                }
                // What there was stays.
                Err(err) => this.news_error = Some(err.message),
            }
            cx.notify();
        });
    }

    pub fn load_insights(&mut self, again: bool, cx: &mut Context<Self>) {
        let fresh = now_ms() - self.insights_at < INSIGHTS_FRESH_MS;
        if self.insights_loading || (fresh && !again) {
            return;
        }
        self.insights_loading = true;
        self.insights_error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.news_insights().await };
        self.host.ask(work, cx, |this, answer, cx| {
            this.insights_loading = false;
            match answer {
                Ok(latest) => this.took(latest, cx),
                Err(err) => this.insights_error = Some(err.message),
            }
            cx.notify();
        });
    }

    fn took(&mut self, latest: Latest, cx: &mut Context<Self>) {
        self.insights = latest.insights;
        self.insights_at = now_ms();
        self.follow_audio(latest.audio_pending, cx);
    }

    fn load_social(&mut self, again: bool, cx: &mut Context<Self>) {
        let fresh = self.social.is_some() && now_ms() - self.social_at < SOCIAL_FRESH_MS;
        if self.social_loading || (fresh && !again) {
            return;
        }
        self.social_loading = true;
        let api = self.host.api.clone();
        let work = async move { api.news_social().await };
        self.host.ask(work, cx, |this, answer, cx| {
            this.social_loading = false;
            this.social_failed = answer.is_err();
            if let Ok(social) = answer {
                this.social = Some(social);
                this.social_at = now_ms();
            }
            cx.notify();
        });
    }

    // --- Another analysis ----------------------------------------------------------------

    fn write(&mut self, cx: &mut Context<Self>) {
        if self.writing.is_some() {
            return;
        }
        let before = self.insights.as_ref().map_or(0, |it| it.generated_at);
        let since = now_ms();
        self.writing = Some(since);
        self.write_error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.refresh_news().await };
        self.host
            .ask(work, cx, move |this, answer, cx| match answer {
                Ok(true) => this.wait(before, since, cx),
                // One was asked for a moment ago: what there is now.
                Ok(false) => {
                    this.stop(None, cx);
                    this.load_insights(true, cx);
                }
                Err(err) => this.stop(Some(err.message), cx),
            });
    }

    /// Until there is one newer than `before`, or word that it couldn't be written.
    fn wait(&mut self, before: i64, since: i64, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self._writing = Some(cx.spawn(async move |this, cx| {
            while now_ms() - since < WAIT_MS {
                cx.background_executor().timer(POLL).await;
                let api = host.api.clone();
                let answer = host
                    .background
                    .run(async move { api.news_insights().await });
                // Dropped only when the app is closing.
                let Ok(answer) = answer.await else { return };
                let goes_on = this.update(cx, |this, cx| this.heard_of(answer, before, since, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let late = "El análisis está tardando más de lo normal. Vuelve a mirar en un \
                            minuto.";
                this.stop(Some(late.into()), cx);
            });
        }));
    }

    /// `true`: it is still being written.
    fn heard_of(
        &mut self,
        answer: Result<Latest, ApiError>,
        before: i64,
        since: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        let latest = match answer {
            Ok(latest) => latest,
            // The network went for a moment: the server is still at it.
            Err(err) if err.status == 0 => return true,
            Err(err) => {
                self.stop(Some(err.message), cx);
                return false;
            }
        };
        match latest.answers(before, since) {
            Wait::GoesOn => true,
            Wait::Arrived => {
                self.insights_error = None;
                self.took(latest, cx);
                self.stop(None, cx);
                false
            }
            Wait::Failed(why) => {
                self.stop(Some(why), cx);
                false
            }
        }
    }

    fn stop(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.writing = None;
        self.write_error = error;
        self._writing = None;
        cx.notify();
    }

    /// Asks for the analysis again until it brings its audio, or it is known that it won't.
    fn follow_audio(&mut self, pending: bool, cx: &mut Context<Self>) {
        self.audio_pending = pending;
        if !pending || self._audio.is_some() {
            return;
        }
        let host = self.host.clone();
        self._audio = Some(cx.spawn(async move |this, cx| {
            for _ in 0..AUDIO_POLLS {
                cx.background_executor().timer(AUDIO_POLL).await;
                let api = host.api.clone();
                let answer = host
                    .background
                    .run(async move { api.news_insights().await });
                let Ok(answer) = answer.await else { return };
                let Ok(latest) = answer else { continue };
                let goes_on = this.update(cx, |this, _| this.heard_audio(latest));
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.audio_pending = false;
                this._audio = None;
                cx.notify();
            });
        }));
    }

    /// `true`: it is still being made.
    fn heard_audio(&mut self, latest: Latest) -> bool {
        let here = self.insights.as_ref().map(|it| it.generated_at);
        match latest.insights {
            Some(it) if it.audio.is_some() && Some(it.generated_at) == here => {
                self.insights = Some(it);
                false
            }
            _ => latest.audio_pending,
        }
    }

    // --- The questions -------------------------------------------------------------------

    pub fn ask(&mut self, question: &str, cx: &mut Context<Self>) {
        let question: String = question.trim().chars().take(MAX_QUESTION).collect();
        if question.is_empty() || self.asking {
            return;
        }
        self.said = news::answered(&self.said);
        self.send(question, cx);
    }

    /// The last question again, if it has no answer.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        if let Some(last) = self.said.pop_if(|it| it.who == Speaker::User) {
            self.send(last.content, cx);
        }
    }

    fn send(&mut self, question: String, cx: &mut Context<Self>) {
        let before = self.said.clone();
        self.said.push(Said {
            who: Speaker::User,
            content: question.clone(),
            sources: Vec::new(),
        });
        self.asking = true;
        self.ask_error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.ask_news(&question, &before).await };
        self.host.ask(work, cx, |this, answer, cx| {
            this.asking = false;
            // Empty: it was cleared meanwhile, and the answer would be to nothing.
            if !this.said.is_empty() {
                match answer {
                    Ok(answer) => this.said.push(answer),
                    Err(err) => this.ask_error = Some(err.message),
                }
            }
            cx.notify();
        });
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.said.clear();
        self.ask_error = None;
        cx.notify();
    }
}
