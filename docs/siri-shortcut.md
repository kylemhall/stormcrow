# Building the Siri Shortcut

Stormcrow can't register with Siri directly, because only native apps can.
Instead, one person builds an Apple Shortcut once and shares it as an iCloud
link. Everyone else installs it with one tap and pastes in their own capture
token. These steps are for that one person.

The finished Shortcut asks what to add and how urgent it is, sends both to
`/api/v1/capture`, and reads back what Stormcrow answers, such as "Added to
your Inbox as Today."

## Build it

These steps use the Shortcuts app on an iPhone. On a Mac the actions are the
same.

1. Open **Shortcuts** and tap **+** to make a new shortcut. Name it
   **Add to Stormcrow**. The name is what people say to Siri: "Hey Siri,
   Add to Stormcrow".
2. Add a **Text** action. Type your Stormcrow address with no trailing slash,
   for example `https://stormcrow.example.org`.
3. Add **Set Variable**. Name the variable `Server`, with the Text from step 2
   as its input.
4. Add another **Text** action and type `paste-your-token-here`. Don't put a
   real token here: whatever this action holds is shared with everyone who
   installs the Shortcut.
5. Add **Set Variable** named `Token`, with the Text from step 4 as its input.
6. Add **Ask for Input**. Set the type to **Text** and the prompt to
   `What should I add?`.
7. Add **Set Variable** named `Task`, with **Provided Input** as its input.
8. Add another **Ask for Input**. Set the type to **Text**, the prompt to
   `How urgent? No rush, soon, this week, today, or now.`, and the
   **Default Answer** to `No rush`.
9. Add **Set Variable** named `Priority`, with that **Provided Input** as its
   input.
10. Add **Get Contents of URL**:
    - URL: insert the `Server` variable, then type `/api/v1/capture` straight
      after it.
    - Tap **Show More**. Method: **POST**.
    - Headers: add one. Key `Authorization`, value `Bearer ` (with the space)
      followed by the `Token` variable.
    - Request Body: **JSON**. Add a Text field with key `text` and the `Task`
      variable as its value, and a second Text field with key `priority` and
      the `Priority` variable as its value.
11. Add **Speak Text** with **Contents of URL** as its input. Siri reads out
    Stormcrow's reply, including any problem, such as an expired token.
12. Open the Shortcut's details (the **ⓘ** button), go to **Setup**, and add
    two **Import Questions**:
    - On the Text action from step 2: `What is your Stormcrow address?` Leave
      your address as the default answer.
    - On the Text action from step 4: `Paste your capture token from
      Stormcrow's Settings.`
13. Test it with your own token. Temporarily replace `paste-your-token-here`
    with a token from Stormcrow's Settings, say "Hey Siri, Add to Stormcrow",
    then put the placeholder back.

## Share it

1. In the Shortcuts app, long-press the Shortcut, choose **Share**, then
   **Copy iCloud Link**.
2. Set `SIRI_SHORTCUT_URL` on the server to that link and redeploy. The
   Settings page then shows an "add the Siri Shortcut" link with the steps
   below.

If you change the Shortcut later, share it again. The iCloud link points at a
copy made when it was shared.

## What staff do

These steps are also shown in Stormcrow's Settings, under "Siri and capture
tokens".

1. In Stormcrow's Settings, create a capture token and copy it. It is shown
   once.
2. On the iPhone, open the Shortcut link and tap **Add Shortcut**.
3. Answer the two questions: the Stormcrow address (already filled in) and
   the token.
4. Say "Hey Siri, Add to Stormcrow".

The Shortcut syncs through iCloud to the person's iPad, Mac and Apple Watch.
HomePod can run it once Personal Requests is turned on in the Home app.

## Things to check when you build it

- Saying nothing at the priority question. The server files anything it
  doesn't understand, including an empty answer, as "No rush" and says so.
  What Siri itself does after a silence, whether it uses the default answer
  or ends the Shortcut, varies by iOS version. Try it once.
- Revoking a token in Stormcrow's Settings stops that Shortcut at once. Siri
  then says "Stormcrow didn't accept that token. Make a new one in
  Stormcrow's settings."
